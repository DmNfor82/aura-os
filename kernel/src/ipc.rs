/* ============================================================
   src/ipc.rs  : IPC «точка-точка» через ядро.
   У каждой задачи — очередь входящих сообщений (кольцевой буфер).
   Блокировка честная: ST_BLOCKED не снимается тиком — только
   контрагентом.
   ============================================================ */

use crate::config::current_task_id;
use crate::sched::{block_ipc, wake_if_blocked, write_x0, task_count, MAX_TASKS};
use core::sync::atomic::{AtomicU64, Ordering};
   
/// Ёмкость очереди входящих у каждой задачи.
/// Шаг 13c: вернули 8 (демо-значение 2 шага 12 отработало).
const Q_CAP: usize = 8;
   
/// Причины блокировки (планировщику не видны, только ipc).
const R_NONE: u8 = 0;   /* не заблокирована на IPC */
const R_RECV: u8 = 1;   /* ждёт сообщение в свою очередь */
const R_SEND: u8 = 2;   /* ждёт место в чужую очередь */
   
/// Коды возврата SVC #3 через x0 отправителя.
pub const IPC_OK: u64 = 0;
pub const IPC_ERR_DST: u64 = 1;   /* несуществующий адресат */

/* Статистика IPC */
static mut IPC_STATS: [AtomicU64; 5] = [
    AtomicU64::new(0),  // success
    AtomicU64::new(0),  // fail
    AtomicU64::new(0),  // avg_queue
    AtomicU64::new(0),  // latency
    AtomicU64::new(0)   // pending
];
   
/* --- Очереди: кольцевой буфер на задачу ---
    QHEAD — индекс самого старого элемента, QCOUNT — сколько лежит. */
static mut Q:      [[u64; Q_CAP]; MAX_TASKS] = [[0; Q_CAP]; MAX_TASKS];
static mut QCOUNT: [usize; MAX_TASKS] = [0; MAX_TASKS];
static mut QHEAD:  [usize; MAX_TASKS] = [0; MAX_TASKS];
   
/// Причина блокировки и партнёр (для R_SEND — адресат очереди).
static mut B_REASON: [u8; MAX_TASKS] = [R_NONE; MAX_TASKS];
static mut B_PEER:   [usize; MAX_TASKS] = [0; MAX_TASKS];
   
/// Парковка: сообщение отправителя, не влезшее в полную очередь.
static mut PENDING_MSG: [u64; MAX_TASKS] = [0; MAX_TASKS];
   
/* Шаг 13c: замок IPC. */
static LOCK: crate::lock::SpinLock = crate::lock::SpinLock::new();
      
#[inline]
fn ipc_lock() -> u64 {
    unsafe { core::ptr::addr_of!(LOCK).as_ref().unwrap().lock() }
}

#[inline]
fn ipc_unlock(daif: u64) {
    unsafe { core::ptr::addr_of!(LOCK).as_ref().unwrap().unlock(daif) }
}


/* --- volatile-обёртки: единственный легальный доступ --- */
fn ld_qcount(t: usize) -> usize { unsafe { core::ptr::addr_of!(QCOUNT[t]).read_volatile() } }
fn st_qcount(t: usize, v: usize) { unsafe { core::ptr::addr_of_mut!(QCOUNT[t]).write_volatile(v) } }
fn ld_qhead(t: usize) -> usize { unsafe { core::ptr::addr_of!(QHEAD[t]).read_volatile() } }
fn st_qhead(t: usize, v: usize) { unsafe { core::ptr::addr_of_mut!(QHEAD[t]).write_volatile(v) } }
fn ld_buf(t: usize, i: usize) -> u64 { unsafe { core::ptr::addr_of!(Q[t][i]).read_volatile() } }
fn st_buf(t: usize, i: usize, v: u64) { unsafe { core::ptr::addr_of_mut!(Q[t][i]).write_volatile(v) } }
fn reason(t: usize) -> u8 { unsafe { core::ptr::addr_of!(B_REASON[t]).read_volatile() } }
fn st_reason(t: usize, r: u8) { unsafe { core::ptr::addr_of_mut!(B_REASON[t]).write_volatile(r) } }
fn peer(t: usize) -> usize { unsafe { core::ptr::addr_of!(B_PEER[t]).read_volatile() } }
fn st_peer(t: usize, p: usize) { unsafe { core::ptr::addr_of_mut!(B_PEER[t]).write_volatile(p) } }
fn ld_pending(t: usize) -> u64 { unsafe { core::ptr::addr_of!(PENDING_MSG[t]).read_volatile() } }
fn st_pending(t: usize, v: u64) { unsafe { core::ptr::addr_of_mut!(PENDING_MSG[t]).write_volatile(v) } }
fn clear_reason(t: usize) { st_reason(t, R_NONE); }

/// Диагностика IPC: дамп очередей и причин блокировки.
/// Пока не вызывается из ядра — используется вручную при
/// отладке (подключается по мере надобности, см. конспект run105–108).
#[allow(dead_code)]
pub fn snap_ipc() {
    let daif = ipc_lock();
    for t in 0..task_count() {
        crate::println!("[IPC] t{} q={} r={} peer={} pend={:#x}",
            t, ld_qcount(t), reason(t), peer(t), ld_pending(t));
    }
    ipc_unlock(daif);
}

/* Положить в конец кольцевой очереди задачи t (место проверено). */
fn qpush(t: usize, m: u64) {
    let i = (ld_qhead(t) + ld_qcount(t)) % Q_CAP;
    st_buf(t, i, m);
    st_qcount(t, ld_qcount(t) + 1);
}
   
/* Взять самый старый элемент очереди задачи t (непустота проверена). */
fn qpop(t: usize) -> u64 {
    let i = ld_qhead(t);
    let m = ld_buf(t, i);
    st_qhead(t, (i + 1) % Q_CAP);
    st_qcount(t, ld_qcount(t) - 1);
    m
}
   
/* Результат ТЕКУЩЕГО SVC пишем в живой фрейм — аргумент `frame`.
    FRAMES[cur] сюда не годится: у задачи, ещё ни разу не спавшей,
    там мёртвый стартовый фрейм из spawn. Актуален FRAMES[t] только
    для чужих/спящих задач — sleep/block_ipc сохранили туда их
    живой фрейм. */
unsafe fn ret_x0(frame: usize, v: u64) {
    (frame as *mut u64).write_volatile(v);
}
   
/// SVC #3: отправить сообщение. dst — ENDPOINT (реестр ep.rs резолвит
/// в task id; до 21b здесь был алиас endpoint = task id — мина из run65).
/// Возвращает фрейм, который продолжаем: свой (отправка уместилась или
/// ошибка) либо чужой (мы заблокировались).
pub fn send(dst_ep: usize, msg: u64, frame: usize) -> usize {
    let daif = ipc_lock();

    let cur = current_task_id();

    // 21b: резолвинг endpoint → task id. Неизвестный endpoint —
    // IPC_ERR_DST (бывший путь «несуществующий адресат», семантика та же).
    let dst = match crate::ep::lookup(dst_ep) {
        Some(t) => t,
        None => {
            unsafe { ret_x0(frame, IPC_ERR_DST); }
            unsafe { IPC_STATS[1].fetch_add(1, Ordering::Relaxed); }
            ipc_unlock(daif);
            return frame;
        }
    };

    // Очередь получателя полна
    if ld_qcount(dst) >= Q_CAP {
        unsafe { IPC_STATS[3].fetch_add(1, Ordering::Relaxed); }
        st_pending(cur, msg);
        st_reason(cur, R_SEND);
        st_peer(cur, dst);
        ipc_unlock(daif);
        return block_ipc(frame);
    }

    // Получатель спит на пустой очереди
    if reason(dst) == R_RECV {
        if crate::sched::wake_with_x0(dst, msg) {
            // Разбудили под замком — сообщение ушло через x0.
            clear_reason(dst);
        } else {
            // Окно: получатель ещё не в block_ipc — сообщение в очередь,
            // следующий recv его заберёт.
            qpush(dst, msg);
        }
        unsafe { ret_x0(frame, IPC_OK); }
        ipc_unlock(daif);
        return frame;
    }

    // Обычная доставка
    qpush(dst, msg);
    unsafe { IPC_STATS[0].fetch_add(1, Ordering::Relaxed); }
    unsafe { ret_x0(frame, IPC_OK); }
    ipc_unlock(daif);
    frame
}

/// SVC #4: получить сообщение. Результат — через x0 фрейма.
pub fn recv(frame: usize) -> usize {
    let daif = ipc_lock();
    
    let cur = current_task_id();
    
    // Очередь пуста
    if ld_qcount(cur) == 0 {
        unsafe { IPC_STATS[4].fetch_add(1, Ordering::Relaxed); }
        st_reason(cur, R_RECV);
        ipc_unlock(daif);
        return block_ipc(frame);
    }
    
    // Есть сообщение
    let m = qpop(cur);
    unsafe { IPC_STATS[2].fetch_add(1, Ordering::Relaxed); }
    
    let mut space = Q_CAP - ld_qcount(cur);
    for t in 0..task_count() {
        if space == 0 { break; }
        if reason(t) == R_SEND && peer(t) == cur {
            if crate::sched::wake_with_x0(t, IPC_OK) {
                qpush(cur, ld_pending(t));
                clear_reason(t);
                space -= 1;
            }
            // false: отправитель ещё не заблокировался — оставляем
            // запаркованным, развернём на следующем скане.
        }
    }
    
    unsafe { ret_x0(frame, m); }
    ipc_unlock(daif);
    frame
}


/* Шаг 20a: kernel-событие в очередь задачи — без блокировки и без парковки.
   send() при полной очереди паркует ТЕКУЩУЮ задачу; из контекста ядра
   (on_tick, fault-путь) это исказило бы состояние невиновной задачи.
   kernel_notify не блокирует никогда: некуда — дроп и false.
   Порядок захватов сохранён: IPC_LOCK → SCHED_LOCK (write_x0/wake_if_blocked). */
pub fn kernel_notify(dst: usize, msg: u64) -> bool {
    let daif = ipc_lock();
    if dst >= task_count() {
        ipc_unlock(daif);
        return false;
    }
    if ld_qcount(dst) >= Q_CAP {
        ipc_unlock(daif);
        return false;
    }
    if reason(dst) == R_RECV
        && crate::sched::ld_state(dst) == crate::sched::ST_BLOCKED
    {
        clear_reason(dst);
        write_x0(dst, msg);
        wake_if_blocked(dst);
        ipc_unlock(daif);
        return true;
    }
    qpush(dst, msg);
    ipc_unlock(daif);
    true
}