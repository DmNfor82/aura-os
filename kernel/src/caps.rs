/* ============================================================
   src/caps.rs — capability-таблица: kind/rights/valid на слот.
   check() смотрит в таблицу без кэша: token — часть запроса,
   его нельзя игнорировать (иначе 99 пройдёт после успешной
   проверки 0 — баг, видимый как [U] alive 5).
   Шаг 19c: mmio_resource — svc #6 берёт PA/size из токена, не от пользователя
   ============================================================ */

use core::sync::atomic::{AtomicU64, Ordering};
use core::ptr;
use crate::lock::SpinLock;
use crate::sched::MAX_TASKS;

static CAPS_STATS: [AtomicU64; 4] = [
    AtomicU64::new(0),  // успешные проверки
    AtomicU64::new(0),  // неудачные проверки
    AtomicU64::new(0),  // операции отзыва
    AtomicU64::new(0),  // операции проверки прав
];

const CAPS_PER_TASK: usize = 4;

pub const CAP_SEND: u8 = 2;
pub const CAP_RECV: u8 = 3;
pub const CAP_MMIO: u8 = 5;
pub const CAP_SUP:  u8 = 6;
pub const CAP_IRQ:  u8 = 7;   // шаг 22: право на прерывание; IntID в res_base

pub const RIGHT_EXEC: u32 = 1;

pub const SVC_ERR: u64 = 2;


// ─── Ramfs v1 (шаг 28): право на разделяемую страницу RAM ───
// В отличие от CAP_MMIO (device-PA из манифеста), CAP_PAGE —
// страница из PMM, выданная при спавне и замапленная в оба AS
// (клиент и ramfs). Токен слота = идентификатор клиента:
// слоты грантов уникальны, чужой токен у процесса возникнуть
// не может. PA — в res_base, размер — res_size (= FRAME_SIZE).
pub const CAP_PAGE: u8 = 8;
pub const RIGHT_READ:  u32 = 2;
pub const RIGHT_WRITE: u32 = 4;


#[derive(Copy, Clone)]
struct CapCell {
    kind: u8,
    rights: u32,
    valid: bool,
    res_base: u64,   // база ресурса (для CAP_MMIO)
    res_size: u64,
}

pub enum SendCheck {
    Ok,
    BadToken,
    BadEndpoint,
}

/// Проверка CAP_PAGE для запроса к ramfs. need_write: WRITE-операция
/// требует оба права; остальные — только чтение. Отказ считается
/// в CAPS_STATS[1] — попадает в denial-канал run127.
pub fn check_page(task: usize, token: u64, need_write: bool) -> bool {
    if task >= MAX_TASKS { return false; }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let daif = caps_lock();
    let (k, r, v, b, s) = unsafe {
        (
            ptr::read_volatile(&CAPS[task][slot].kind),
            ptr::read_volatile(&CAPS[task][slot].rights),
            ptr::read_volatile(&CAPS[task][slot].valid),
            ptr::read_volatile(&CAPS[task][slot].res_base),
            ptr::read_volatile(&CAPS[task][slot].res_size),
        )
    };
    caps_unlock(daif);

    let need = if need_write { RIGHT_READ | RIGHT_WRITE } else { RIGHT_READ };
    let ok = v && k == CAP_PAGE && (r & need) == need
        && s == crate::config::FRAME_SIZE as u64
        && b >= crate::config::RAM_BASE as u64
        && b < (crate::config::RAM_BASE + crate::config::RAM_SIZE) as u64;

    if ok { CAPS_STATS[0].fetch_add(1, Ordering::Relaxed); }
    else  { CAPS_STATS[1].fetch_add(1, Ordering::Relaxed); }
    ok
}

/// Проверка send: token валиден, kind=CAP_SEND, endpoint совпадает с dst.
/// Отдельный путь от check() — без двойного счёта в CAPS_STATS.
/// Endpoint хранится в res_base: капа всегда привязана к ресурсу,
/// для CAP_MMIO это PA-регион, для CAP_SEND — номер endpoint.
pub fn check_send(task: usize, token: u64, dst: usize) -> SendCheck {
    if task >= MAX_TASKS { return SendCheck::BadToken; }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK { return SendCheck::BadToken; }

    let daif = caps_lock();
    let (k, r, v, ep) = unsafe {
        (
            ptr::read_volatile(&CAPS[task][slot].kind),
            ptr::read_volatile(&CAPS[task][slot].rights),
            ptr::read_volatile(&CAPS[task][slot].valid),
            ptr::read_volatile(&CAPS[task][slot].res_base),
        )
    };
    caps_unlock(daif);

    if !v || k != CAP_SEND || (r & RIGHT_EXEC) == 0 {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return SendCheck::BadToken;
    }
    if (ep as usize) != dst {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return SendCheck::BadEndpoint;
    }
    CAPS_STATS[0].fetch_add(1, Ordering::Relaxed);
    SendCheck::Ok
}

/// Грант CAP_SEND с привязкой к endpoint (endpoint в res_base).
pub fn grant_send(task: usize, slot: usize, endpoint: usize) -> u64 {
    grant_resource(task, slot, CAP_SEND, RIGHT_EXEC, endpoint as u64, 0)
}
   
static mut CAPS: [[CapCell; CAPS_PER_TASK]; MAX_TASKS] =
   [[CapCell { kind: 0, rights: 0, valid: false, res_base: 0, res_size: 0 }; CAPS_PER_TASK]; MAX_TASKS];
   
static CAPS_LOCK: SpinLock = SpinLock::new();
   
pub fn caps_lock() -> u64 {
    CAPS_LOCK.lock()
}

pub fn caps_unlock(daif: u64) {
    CAPS_LOCK.unlock(daif)
}

fn st_cap(t: usize, s: usize, kind: u8, rights: u32) {
    unsafe {
        ptr::write_volatile(&mut CAPS[t][s].kind, kind);
        ptr::write_volatile(&mut CAPS[t][s].rights, rights);
        ptr::write_volatile(&mut CAPS[t][s].valid, true);
    }
}

fn ld_cap(t: usize, s: usize) -> (u8, u32, bool) {
    unsafe {
        (
            ptr::read_volatile(&CAPS[t][s].kind),
            ptr::read_volatile(&CAPS[t][s].rights),
            ptr::read_volatile(&CAPS[t][s].valid),
        )
    }
}

pub fn grant(task: usize, slot: usize, kind: u8, rights: u32) -> u64 {
    assert!(task < MAX_TASKS && slot < CAPS_PER_TASK, "caps: bad grant");
    let daif = caps_lock();
    CAPS_STATS[3].fetch_add(1, Ordering::Relaxed);
    st_cap(task, slot, kind, rights);
    caps_unlock(daif);
    slot as u64
}

   /// Грант capability с привязкой к ресурсу (шаг 18: CAP_MMIO).
pub fn grant_resource(task: usize, slot: usize, kind: u8, rights: u32,
            base: u64, size: u64) -> u64 {
    assert!(task < MAX_TASKS && slot < CAPS_PER_TASK, "caps: bad grant");
    let daif = caps_lock();
    CAPS_STATS[3].fetch_add(1, Ordering::Relaxed);
    st_cap(task, slot, kind, rights);
    unsafe {
        ptr::write_volatile(&mut CAPS[task][slot].res_base, base);
        ptr::write_volatile(&mut CAPS[task][slot].res_size, size);
    }
    caps_unlock(daif);
    slot as u64
}
   
/// Containment-проверка MMIO-доступа: [addr, addr+len) целиком внутри ресурса.
pub fn check_mmio(task: usize, token: u64, addr: u64, len: u64) -> bool {
    if task >= MAX_TASKS { return false; }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let daif = caps_lock();
    let (k, r, v, b, s) = unsafe {
        (
            ptr::read_volatile(&CAPS[task][slot].kind),
            ptr::read_volatile(&CAPS[task][slot].rights),
            ptr::read_volatile(&CAPS[task][slot].valid),
            ptr::read_volatile(&CAPS[task][slot].res_base),
            ptr::read_volatile(&CAPS[task][slot].res_size),
        )
    };
    caps_unlock(daif);

    let result = v && k == CAP_MMIO && (r & RIGHT_EXEC) != 0
        && addr >= b
        && addr.saturating_add(len) <= b.saturating_add(s);

    if result { CAPS_STATS[0].fetch_add(1, Ordering::Relaxed); }
    else      { CAPS_STATS[1].fetch_add(1, Ordering::Relaxed); }
    result
}

/// Шаг 19c: выдать PA/размер ресурса по токену CAP_MMIO.
/// Возвращает Some((pa, size)) только для валидной капы.
pub fn mmio_resource(task: usize, token: u64) -> Option<(u64, u64)> {
    if task >= MAX_TASKS { return None; }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let daif = caps_lock();
    let (k, r, v, b, s) = unsafe {
        (
            ptr::read_volatile(&CAPS[task][slot].kind),
            ptr::read_volatile(&CAPS[task][slot].rights),
            ptr::read_volatile(&CAPS[task][slot].valid),
            ptr::read_volatile(&CAPS[task][slot].res_base),
            ptr::read_volatile(&CAPS[task][slot].res_size),
        )
    };
    caps_unlock(daif);

    if v && k == CAP_MMIO && (r & RIGHT_EXEC) != 0 {
        CAPS_STATS[0].fetch_add(1, Ordering::Relaxed);
        Some((b, s))
    } else {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        None
    }
}

pub fn check(task: usize, token: u64, kind: u8, needed: u32) -> bool {
    if task >= MAX_TASKS {
        return false;
    }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let daif = caps_lock();
    let (k, r, v) = ld_cap(task, slot);
    caps_unlock(daif);
    let result = v && k == kind && (r & needed) != 0;
    if result {
        CAPS_STATS[0].fetch_add(1, Ordering::Relaxed);
    } else {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
    }
    result
}

/// Шаг 22: выдать IntID ресурса по токену CAP_IRQ.
/// Возвращает Some(intid) только для валидной капы.
/// API чтения пары к grant-пути CAP_IRQ (grant_apply). Пока читателей
/// нет — virq использует захардкоженный IntID 33; читатель появится
/// с динамической привязкой IRQ (svc-запрос ресурса).
pub fn irq_resource(task: usize, token: u64) -> Option<u64> {
    if task >= MAX_TASKS { return None; }
    let slot = token as usize;
    if slot >= CAPS_PER_TASK {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let daif = caps_lock();
    let (k, r, v, b) = unsafe {
        (
            ptr::read_volatile(&CAPS[task][slot].kind),
            ptr::read_volatile(&CAPS[task][slot].rights),
            ptr::read_volatile(&CAPS[task][slot].valid),
            ptr::read_volatile(&CAPS[task][slot].res_base),
        )
    };
    caps_unlock(daif);

    if v && k == CAP_IRQ && (r & RIGHT_EXEC) != 0 {
        CAPS_STATS[0].fetch_add(1, Ordering::Relaxed);
        Some(b)
    } else {
        CAPS_STATS[1].fetch_add(1, Ordering::Relaxed);
        None
    }
}