/* ============================================================
src/sched.rs — планировщик, 8 ядер.
Видимости:
    pub           — API, используемый другими модулями ядра
    pub(crate)    — для supervisor.rs и будущих сервисов в ядре
    private       — только внутри sched.rs (мутаторы st_*, pick_next,
                    schedule_locked, sched_lock/unlock, wake_notify)
Инвариант: st_* не выходят за пределы модуля — только sched
владеет FRAMES/STATES/WAKE_AT.
============================================================ */
use crate::lock::SpinLock;
use crate::config::{current_task_id, set_current_task, current_cpu_id, INVALID_TASK};

#[cfg(feature = "trace")]
macro_rules! trace {
    ($($arg:tt)*) => { crate::println!($($arg)*) }
}
#[cfg(not(feature = "trace"))]
macro_rules! trace {
    ($($arg:tt)*) => { if false { crate::println!($($arg)*); } }
}
pub const MAX_TASKS: usize = 8;

const STACK_SIZE: usize = 16 * 1024;
const FRAME_SIZE: usize = 288;
const SPSR_INIT: u64 = 0x5;
const SPSR_INIT_EL0: u64 = 0x0;

pub const ST_READY:    u8 = 1;
pub const ST_RUNNING:  u8 = 2;
pub const ST_SLEEPING: u8 = 3;
pub const ST_BLOCKED:  u8 = 4;

static SCHED_LOCK: SpinLock = SpinLock::new();

static mut STACKS:   [[u8; STACK_SIZE]; MAX_TASKS] = [[0; STACK_SIZE]; MAX_TASKS];
static mut FRAMES:   [usize; MAX_TASKS] = [0; MAX_TASKS];
static mut STATES:   [u8; MAX_TASKS] = [0; MAX_TASKS];
static mut WAKE_AT:  [u64; MAX_TASKS] = [0; MAX_TASKS];
static mut AFFINITY: [u8; MAX_TASKS] = [0; MAX_TASKS];
static mut COUNT:    usize = 0;
static mut TICKS:    u64 = 0;

// Шаг 19a: per-task таблицы трансляции (PA). 0 = kernel-задача
// (использует глобальный L1). Инвариант видимости: как FRAMES/STATES —
// пишется только здесь, читается наружу через ld_*/set_*/take_*.
static mut PT_L1: [usize; MAX_TASKS] = [0; MAX_TASKS];
static mut PT_L2: [usize; MAX_TASKS] = [0; MAX_TASKS];
static mut PT_L3: [usize; MAX_TASKS] = [0; MAX_TASKS];

fn ld_pt_l1(i: usize) -> usize {
    unsafe { core::ptr::addr_of!(PT_L1[i]).read_volatile() }
}

/// Привязать таблицы к задаче (до старта). Вызывает user.rs после spawn.
pub fn set_pt(task: usize, l1: usize, l2: usize, l3: usize) {
    assert!(task < MAX_TASKS, "set_pt: bad task");
    unsafe {
        core::ptr::addr_of_mut!(PT_L1[task]).write_volatile(l1);
        core::ptr::addr_of_mut!(PT_L2[task]).write_volatile(l2);
        core::ptr::addr_of_mut!(PT_L3[task]).write_volatile(l3);
    }
}

/// Забрать таблицы задачи (при kill): обнулить и вернуть PA.
pub fn take_pt(task: usize) -> (usize, usize, usize) {
    unsafe {
        let l1 = core::ptr::addr_of!(PT_L1[task]).read_volatile();
        let l2 = core::ptr::addr_of!(PT_L2[task]).read_volatile();
        let l3 = core::ptr::addr_of!(PT_L3[task]).read_volatile();
        core::ptr::addr_of_mut!(PT_L1[task]).write_volatile(0);
        core::ptr::addr_of_mut!(PT_L2[task]).write_volatile(0);
        core::ptr::addr_of_mut!(PT_L3[task]).write_volatile(0);
        (l1, l2, l3)
    }
}

/// Шаг 19a: пользовательская ли задача (есть свои таблицы)?
pub(crate) fn is_user_task(i: usize) -> bool {
    ld_pt_l1(i) != 0
}


/// Шаг 19c: таблицы задачи для svc #6 (чтение реестра под замком).
/// l1 == 0 → kernel-задача, маппинг ей не выдаётся (проверка в sync.rs).
pub fn pt_of(task: usize) -> (usize, usize, usize) {
    assert!(task < MAX_TASKS, "pt_of: bad task");
    unsafe {
        let daif = sched_lock();
        let l1 = core::ptr::addr_of!(PT_L1[task]).read_volatile();
        let l2 = core::ptr::addr_of!(PT_L2[task]).read_volatile();
        let l3 = core::ptr::addr_of!(PT_L3[task]).read_volatile();
        sched_unlock(daif);
        (l1, l2, l3)
    }
}

// ─── Внутренняя блокировка (только sched.rs) ──────────────────
#[inline]
fn sched_lock() -> u64 {
    SCHED_LOCK.lock()
}
#[inline]
fn sched_unlock(daif: u64) {
    SCHED_LOCK.unlock(daif)
}

// ─── Read-обёртки: доступны crate (supervisor, диагностика) ───
pub(crate) fn ld_ticks() -> u64 {
    unsafe { core::ptr::addr_of!(TICKS).read_volatile() }
}
pub(crate) fn ld_count() -> usize {
    unsafe { core::ptr::addr_of!(COUNT).read_volatile() }
}
pub(crate) fn ld_state(i: usize) -> u8 {
    unsafe { core::ptr::addr_of!(STATES[i]).read_volatile() }
}
pub(crate) fn ld_frame(i: usize) -> usize {
    unsafe { core::ptr::addr_of!(FRAMES[i]).read_volatile() }
}
pub(crate) fn ld_wake(i: usize) -> u64 {
    unsafe { core::ptr::addr_of!(WAKE_AT[i]).read_volatile() }
}
pub(crate) fn ld_affinity(i: usize) -> u8 {
    unsafe { core::ptr::addr_of!(AFFINITY[i]).read_volatile() }
}

// ─── Write-обёртки: только sched.rs ───────────────────────────
fn st_ticks(v: u64) {
    unsafe { core::ptr::addr_of_mut!(TICKS).write_volatile(v) }
}
fn st_count(v: usize) {
    unsafe { core::ptr::addr_of_mut!(COUNT).write_volatile(v) }
}
fn st_state(i: usize, s: u8) {
    unsafe { core::ptr::addr_of_mut!(STATES[i]).write_volatile(s) }
}
fn st_frame(i: usize, v: usize) {
    unsafe { core::ptr::addr_of_mut!(FRAMES[i]).write_volatile(v) }
}
fn st_wake(i: usize, v: u64) {
    unsafe { core::ptr::addr_of_mut!(WAKE_AT[i]).write_volatile(v) }
}
fn st_affinity(i: usize, a: u8) {
    unsafe { core::ptr::addr_of_mut!(AFFINITY[i]).write_volatile(a) }
}

/// Текущее значение счётчика тиков (SVC #2).
pub fn ticks() -> u64 {
    ld_ticks()
}

/// SEV всем ядрам: сигнал «есть готовая задача». Только sched.rs.
#[inline]
fn wake_notify() {
    unsafe { core::arch::asm!("sev") }
}

/// Атомарно под SCHED_LOCK: если задача BLOCKED — записать v в x0
/// её фрейма и поднять в READY. true — разбудили; false — задача ещё
/// не заблокирована (окно гонки), будить нельзя, reason не трогать.
pub fn wake_with_x0(task: usize, v: u64) -> bool {
    unsafe {
        let daif = sched_lock();
        let ok = ld_state(task) == ST_BLOCKED;
        if ok {
            let p = ld_frame(task) as *mut u64;
            p.write_volatile(v);
            st_state(task, ST_READY);
        }
        sched_unlock(daif);
        if ok { wake_notify(); }
        ok
    }
}

/// Обработка тика: инкремент счётчика и пробуждение спящих.
/// Вызывается из irq_dispatch КАЖДОГО ядра: ID30 — PPI.
pub fn on_tick() {
    let daif = sched_lock();
    let t = ld_ticks() + 1;
    st_ticks(t);

    let task_count = ld_count();
    let mut woke = false;
    for i in 0..task_count {
        if ld_state(i) == ST_SLEEPING {
            let w = ld_wake(i);
            if t >= w { st_state(i, ST_READY); woke = true; }
        }
    }
    sched_unlock(daif);          // ← ОТПУСТИТЬ до supervisor

    // Шаг 15: supervisor сам берёт SCHED_LOCK внутри respawn_on_slot
    crate::supervisor::on_tick(t);

    if woke { wake_notify(); }
}

fn stack_top(i: usize) -> u64 {
    unsafe {
        let base = core::ptr::addr_of!(STACKS[i]) as u64;
        (base + STACK_SIZE as u64) & !0xF
    }
}

unsafe fn make_frame(top: u64, entry: usize) -> usize {
    let base = top - FRAME_SIZE as u64;
    let f = base as *mut u64;
    for i in 0..30 { f.add(i).write_volatile(0); }
    f.add(30).write_volatile(0);
    f.add(32).write_volatile(entry as u64);
    f.add(33).write_volatile(SPSR_INIT);
    f.add(34).write_volatile(top);
    base as usize
}

// ─── Создание / публикация задач ──────────────────────────────

/// Создать задачу в скрытом состоянии (баг №20):
/// READY станет только по `start` — после раздачи capability.
pub fn spawn_on(entry: fn() -> !, cpu: u8) -> usize {
    
    let daif = sched_lock();
    let id = ld_count();
    assert!(id < MAX_TASKS, "too many tasks");
    st_count(id + 1);
    st_affinity(id, cpu);
    st_frame(id, unsafe { make_frame(stack_top(id), entry as usize) });
    st_state(id, 0);
    sched_unlock(daif);
    id

}

/// Публикация задачи (READY) — строго после грантов.
pub fn start(id: usize) {
    let daif = sched_lock();
    st_state(id, ST_READY);
    trace!("[START] id={} state[{}]={}", id, id, ld_state(id));
    sched_unlock(daif);
    wake_notify();
}

pub fn spawn(entry: fn() -> !) -> usize {
    spawn_on(entry, 0)
}

/// User-space задача на конкретном ядре. Используется для консоли,
/// чтобы A(cpu0) → console(cpu2) был реально cross-core, а не same-core.
pub fn spawn_user_on(cpu: u8, entry_va: usize, user_stack_top: u64) -> usize {
    unsafe {
        let daif = sched_lock();
        let id = ld_count();
        assert!(id < MAX_TASKS, "too many tasks");
        st_count(id + 1);
        st_affinity(id, cpu);
        let frame = make_frame(stack_top(id), entry_va);
        let f = frame as *mut u64;
        f.add(33).write_volatile(SPSR_INIT_EL0);
        f.add(34).write_volatile(user_stack_top);
        st_frame(id, frame);
        st_state(id, 0);
        sched_unlock(daif);
        id
    }
}

/// Шаг 15: пересоздать задачу в существующем слоте.
/// Слот сохраняется — endpoint в IPC-таблице остаётся валидным
/// для A: она продолжает слать в Q[id], новый B читает оттуда же.
/// GRANT'ы supervisor должен выдать заново перед `start`.
pub fn respawn_on_slot(id: usize, entry: fn() -> !) {
    assert!(id < MAX_TASKS, "respawn: bad slot");
    let daif = sched_lock();
    st_frame(id, unsafe{make_frame(stack_top(id), entry as usize)});
    st_state(id, 0);
    st_wake(id, 0);
    sched_unlock(daif);
}

/// Шаг 20b: пересоздать user-задачу в существующем слоте (блоб жив,
/// меняются только фрейм и state). Зеркало spawn_user_on для respawn.
pub fn respawn_user_on_slot(id: usize, entry_va: usize, user_stack_top: u64) {
    assert!(id < MAX_TASKS, "respawn_user: bad slot");
    let daif = sched_lock();
    let frame = unsafe { make_frame(stack_top(id), entry_va) };
    unsafe {
        let f = frame as *mut u64;
        f.add(33).write_volatile(SPSR_INIT_EL0);
        f.add(34).write_volatile(user_stack_top);
    }
    st_frame(id, frame);
    st_state(id, 0);
    st_wake(id, 0);
    sched_unlock(daif);
}

// ─── Планировщик ──────────────────────────────────────────────

unsafe fn pick_next() -> Option<usize> {
    let cur = current_task_id();
    let me = current_cpu_id() as u8;
    let start = if cur == INVALID_TASK { 0 } else { (cur + 1) % ld_count() };

    for k in 0..ld_count() {
        let i = (start + k) % ld_count();
        if ld_affinity(i) != me { continue; }
        if ld_state(i) == ST_READY { return Some(i); }
    }
    None
}

/// Выбор следующей. Вызывающий держит SCHED_LOCK (daif передан).
/// При простое: отпускает замок, wfe, берёт заново (без рекурсии).
unsafe fn schedule_locked(mut daif: u64) -> (usize, u64) {
    loop {
        if let Some(i) = pick_next() {
            /* Шаг 19a: адресное пространство следующей задачи.
               Kernel→kernel — таблицы общие, msr/tlbi не нужны.
               Любое участие user-задачи — переключение корня. */
            let prev = current_task_id();
            let prev_is_user = prev != INVALID_TASK && ld_pt_l1(prev) != 0;
            let next_is_user = ld_pt_l1(i) != 0;
            if prev_is_user || next_is_user {
                let ttbr = if next_is_user {
                    ld_pt_l1(i) as u64
                } else {
                    crate::arch::aarch64::mmu::kernel_ttbr()
                };
                core::arch::asm!("msr ttbr0_el1, {}", in(reg) ttbr);
                core::arch::asm!("dsb ish");
                core::arch::asm!("tlbi vmalle1");   // ASID-оптимизация — позже
                core::arch::asm!("isb");
            }
            core::arch::asm!("msr daifset, #2");
            set_current_task(i);
            st_state(i, ST_RUNNING);
            let saved: u64;
            core::arch::asm!("mrs {}, daif", out(reg) saved);
            return (ld_frame(i), saved);
        }

        sched_unlock(daif);
        core::arch::asm!("msr daifclr, #2");
        core::arch::asm!("wfe");
        core::arch::asm!("msr daifset, #2");
        daif = sched_lock();
    }
}   
// ─── SVC #0..#2 ──────────────────────────────────────────────

pub fn yield_current(frame: usize) -> usize {
    unsafe {
        let daif = sched_lock();
        if ld_count() == 0 { sched_unlock(daif); return frame; }
        let cur = current_task_id();
        if cur != INVALID_TASK {
            st_frame(cur, frame);
            if ld_state(cur) == ST_RUNNING { st_state(cur, ST_READY); }
        }
        let (r, daif_return) = schedule_locked(daif);
        sched_unlock(daif_return);
        r
    }
}

pub fn sleep(n: u64, frame: usize) -> usize {
    unsafe {
        let daif = sched_lock();
        let cur = current_task_id();
        st_frame(cur, frame);
        let ticks_now = ld_ticks();
        let wake_time = if ticks_now > u64::MAX - n { u64::MAX } else { ticks_now + n };
        st_wake(cur, wake_time);
        st_state(cur, ST_SLEEPING);
        set_current_task(INVALID_TASK);
        let (r, daif_return) = schedule_locked(daif);
        sched_unlock(daif_return);
        r
    }
}

// ─── IPC-блокировка ──────────────────────────────────────────

pub fn block_ipc(frame: usize) -> usize {
    unsafe {
        let daif = sched_lock();
        let cur = current_task_id();
        st_frame(cur, frame);
        st_state(cur, ST_BLOCKED);
        set_current_task(INVALID_TASK);
        let (r, daif_return) = schedule_locked(daif);
        sched_unlock(daif_return);
        r
    }
}

pub fn wake_if_blocked(task: usize) {
    let daif = sched_lock();
    let woke = ld_state(task) == ST_BLOCKED;
    if woke { st_state(task, ST_READY); }
    sched_unlock(daif);
    if woke { wake_notify(); }
}

pub fn write_x0(task: usize, v: u64) {
    unsafe {
        let daif = sched_lock();
        let p = ld_frame(task) as *mut u64;
        p.write_volatile(v);
        sched_unlock(daif);
    }
}

/// Завершить текущую задачу (из kill_current или terminate).
pub fn terminate_current(_frame: usize) -> usize {
    unsafe {
        let daif = sched_lock();
        let cur = current_task_id();
        st_state(cur, 0);
        set_current_task(INVALID_TASK);
        let (r, daif_return) = schedule_locked(daif);
        sched_unlock(daif_return);
        r
    }
}

// ─── Утилиты / диагностика ───────────────────────────────────

pub fn task_count() -> usize { ld_count() }

