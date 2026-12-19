/* ============================================================
   src/supervisor.rs — шаг 20b + фаза C шага 22: супервизор как
   EL0-процесс; рестарт kernel- И user-задач.
   Ядро владеет МЕХАНИЗМОМ: реестр, restart (svc#7), recovery (D1).
   EL0-супервизор владеет ИСПОЛНЕНИЕМ политики: блоб recv → svc#7.
   События: (REASON << 8) | task_id; маску id делает ядро в svc#7.
   D1: смерть супервизора — фиксированное правило ядра (kill_current
   видит cur == sup_slot → recover_supervisor). Второй иерархии нет.
   ============================================================ */
   use crate::sched::{
    MAX_TASKS, ld_state, ld_wake,
    ST_READY, ST_RUNNING, ST_SLEEPING,
};

pub const REASON_FAULT: u64 = 1;
pub const REASON_SLEEP: u64 = 2;

const MAX_RESTARTS: u32 = 3;
const LEGIT_SLEEP_MAX: u64 = 10;
const SUP_RECOVERY_MAX: u32 = 3;


/// Способ рестарта. Kernel — фрейм на стеке ядра, вход — fn-указатель.
/// User — блоб и таблицы пересобираются заново (kill_current их уже
/// освободил), вход — VA из описи Prog, пере-грант — функция grants.
#[derive(Copy, Clone)]
enum SupEntry {
    Kernel(fn() -> !),
    User(&'static crate::user::Prog, fn(usize)),
}

#[derive(Copy, Clone)]
struct Supervised {
    entry:      Option<SupEntry>,
    grant_fn:   Option<fn(usize)>,   // для Kernel-задач (как было)
    restarts:   u32,
    supervised: bool,
    reported:   bool,   // одно событие на эпизод падения (20a)
}

static mut TABLE: [Supervised; MAX_TASKS] = [Supervised {
    entry: None, grant_fn: None, restarts: 0, supervised: false, reported: false,
}; MAX_TASKS];

static mut SUP_ID: usize = usize::MAX;
static mut SUP_RECOVERIES: u32 = 0;

pub fn set_sup_id(id: usize) {
    unsafe { core::ptr::addr_of_mut!(SUP_ID).write_volatile(id); }
}

/// Слот супервизора — для D1-проверки в kill_current.
pub fn sup_slot() -> usize {
    unsafe { core::ptr::addr_of!(SUP_ID).read_volatile() }
}

/// Kernel-задача: вход fn, опциональный пере-грант.
pub fn register(id: usize, entry: fn() -> !, grant_fn: Option<fn(usize)>) {
    assert!(id < MAX_TASKS, "supervisor: bad id");
    unsafe {
        TABLE[id] = Supervised {
            entry: Some(SupEntry::Kernel(entry)),
            grant_fn,
            restarts: 0,
            supervised: true,
            reported: false,
        };
    }
}

/// Фаза C: user-задача — опись Prog + функция пере-гранта.
pub fn register_user(id: usize, prog: &'static crate::user::Prog,
                     grants: fn(usize)) {
    assert!(id < MAX_TASKS, "supervisor: bad id");
    unsafe {
        TABLE[id] = Supervised {
            entry: Some(SupEntry::User(prog, grants)),
            grant_fn: None,
            restarts: 0,
            supervised: true,
            reported: false,
        };
    }
}

/// Ядро сообщает о фолте user-задачи (до kill_current).
/// Если упал сам супервизор — событие в его же очередь безвредно:
/// после recovery супервизор его прочитает и проигнорирует
/// (task не зарегистрирован). D1-ветка живёт в kill_current.
pub fn report_fault(task: usize) {
    let sup = sup_slot();
    if sup == usize::MAX { return; }
    if crate::ipc::kernel_notify(sup, (REASON_FAULT << 8) | task as u64) {
        crate::println!("[EVT] task {} FAULT → supervisor", task);
    } else {
        crate::println!("[EVT] dropped: supervisor queue full (task {})", task);
    }
}

/// Детект SLEEP_FOREVER → событие супервизору (не respawn!).
/// Вызывать из sched::on_tick ПОСЛЕ sched_unlock(daif).
pub fn on_tick(t: u64) {
    for i in 0..MAX_TASKS {
        let (supervised, reported) = unsafe {
            let s = &TABLE[i];
            (s.supervised, s.reported)
        };
        if !supervised { continue; }

        let state = ld_state(i);

        // Задача работала — сброс счётчика падений и флага события.
        if state == ST_READY || state == ST_RUNNING {
            unsafe { TABLE[i].restarts = 0; TABLE[i].reported = false; }
            continue;
        }

        if state != ST_SLEEPING { continue; }

        let wake = ld_wake(i);
        if wake <= t.saturating_add(LEGIT_SLEEP_MAX) { continue; }

        if reported { continue; }

        let sup = sup_slot();
        if sup == usize::MAX { continue; }

        // reported — только при успешной доставке: при дропе тик повторит.
        if crate::ipc::kernel_notify(sup, (REASON_SLEEP << 8) | i as u64) {
            unsafe { TABLE[i].reported = true; }
            crate::println!("[EVT] task {} SLEEP_FOREVER → supervisor", i);
        } else {
            crate::println!("[EVT] dropped: supervisor queue full (task {})", i);
        }
    }
    
}

/// Шаг 20b + фаза C: svc#7 — перезапуск зарегистрированной задачи.
/// x0 = полный event-слова; id и reason маскирует ядро (не контроль
/// доступа — защита в CAP_SUP и реестре; маска здесь для простоты ABI).
/// Возвращает 0 (ok) или SVC_ERR (denied — паттерн шага 12, не фатально).
pub fn restart(ev: u64) -> u64 {
    let task = (ev & 0xFF) as usize;
    let reason = ev >> 8;

    if task >= MAX_TASKS {
        crate::println!("[SUP] svc#7: bad task id {}", task);
        return crate::caps::SVC_ERR;
    }
    let (supervised, entry, grant_fn) = unsafe {
        let s = &TABLE[task];
        (s.supervised, s.entry, s.grant_fn)
    };
    if !supervised {
        crate::println!("[SUP] svc#7: task {} reason={} — not registered, ignored",
                        task, reason);
        return crate::caps::SVC_ERR;
    }
    let restarts = unsafe { TABLE[task].restarts };
    if restarts >= MAX_RESTARTS {
        crate::println!("[SUP] task {} gave up after {} retries", task, MAX_RESTARTS);
        unsafe { TABLE[task].supervised = false; }
        return crate::caps::SVC_ERR;
    }

    let n = restarts + 1;
    crate::println!("[SUP] svc#7: task {} reason={} restart #{}/{}",
                    task, reason, n, MAX_RESTARTS);

    match entry {
        Some(SupEntry::Kernel(e)) => {
            crate::sched::respawn_on_slot(task, e);
            if let Some(g) = grant_fn { g(task); }
            crate::sched::start(task);
        }
        Some(SupEntry::User(prog, grants)) => {
            // Порядок: восстановить образ и таблицы → пере-грант
            // (включая register_owner — владелец линии ДО первого recv)
            // → публикация READY. Как recover_supervisor: respawn фрейма
            // до пересборки.
            crate::sched::respawn_user_on_slot(task, prog.code_va,
                                               (prog.stack_va + 0x1000) as u64);
            crate::user::rebuild_prog(task, prog);
            grants(task);
            crate::sched::start(task);
        }
        None => {
            crate::println!("[SUP] svc#7: task {} без входа — игнор", task);
            return crate::caps::SVC_ERR;
        }
    }

    unsafe {
        TABLE[task].restarts = n;
        TABLE[task].reported = false;
    }
    crate::println!("[SUP] task {} restarted", task);
    0
}

/// D1: kernel-recovery супервизора. Вызывается из kill_current,
/// когда старые фреймы/таблицы освобождены и контекст переключён
/// (TTBR0 уже не на таблицах умершего). Второй иерархии нет.
pub fn recover_supervisor() {
    let r;
    unsafe {
        SUP_RECOVERIES += 1;
        r = SUP_RECOVERIES;
    }
    if r > SUP_RECOVERY_MAX {
        crate::println!("[SUP] recovery limit reached ({}), running without supervisor",
                        SUP_RECOVERY_MAX);
        return;
    }
    let slot = sup_slot();
    if slot == usize::MAX { return; }

    crate::println!("[SUP] kernel recovery of supervisor ({}/{})", r, SUP_RECOVERY_MAX);
    crate::sched::respawn_user_on_slot(slot, crate::user::SUP_CODE_VA,
                                       crate::user::SUP_STACK_TOP_VA as u64);
    crate::user::rebuild_sup(slot);
    crate::sched::start(slot);
    crate::println!("[SUP] supervisor recovered (slot {})", slot);
}