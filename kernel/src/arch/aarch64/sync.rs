/* ============================================================
   src/arch/aarch64/sync.rs — обработчик Sync-исключений.
   ELR_EL1 после SVC уже указывает на следующую инструкцию.

   Доставка IPC: атомарный wake_with_x0 под SCHED_LOCK — либо
   сообщение записано в x0 фрейма получателя и задача поднята
   в READY, либо (окно гонки: получатель ещё не заблокировался)
   сообщение легло в очередь и будет прочитано следующим recv.
   Потерянные wake невозможны по построению (см. run105–108).

   Шаг 18: svc #5 не используется — console пишет в UART
   через MMIO, а не через kernel log.
   Шаг 19c: svc #6 — request-mapping через CAP_MMIO; PA живёт
   в токене. Шаг 22: svc #8 irq_get — IntID из CAP_IRQ токена.
   ============================================================ */

use crate::arch::aarch64::exception::ExceptionFrame;
use core::arch::asm;

fn read_esr() -> u64 {
    let v: u64;
    unsafe { asm!("mrs {}, esr_el1", out(reg) v); }
    v
}

const EC_SVC_A64: u64 = 0x15;
   
#[no_mangle]
pub extern "C" fn sync_dispatch(frame: *mut ExceptionFrame) -> *mut ExceptionFrame {
    if crate::panicked() {
        loop { core::hint::spin_loop(); }
    }

    const EC_IABORT_LOWER: u64 = 0x20;
    const EC_DABORT_LOWER: u64 = 0x24;

    let esr = read_esr();
    let ec = (esr >> 26) & 0x3F;
    let from_el0 = unsafe { (*frame).spsr } & 0xF == 0;

    if ec != EC_SVC_A64 {
        /* Шаг 19a: abort из EL0 у задачи со своими таблицами — изоляция
        сработала. Убить процесс, вернуться в планировщик: kill_current
        переключает контекст и возвращает фрейм следующей задачи. */
        let cur = crate::config::current_task_id();
        if from_el0
            && (ec == EC_IABORT_LOWER || ec == EC_DABORT_LOWER)
            && cur != crate::config::INVALID_TASK
            && crate::sched::is_user_task(cur)
        {
            return crate::user::handle_user_fault(ec, esr, frame as usize)
                as *mut ExceptionFrame;
        }
        // Контракт dispatch: не-SVC исключение = ядерная политика halt,
        // функция не возвращается (-> !). Провал в SVC-разбор невозможен
        // по типам: расходимость ветки завершает sync_dispatch.
        crate::arch::aarch64::exception::dispatch(frame);
    }

    let imm = esr & 0xFFFF;
    if from_el0 {
        handle_user_svc(frame, imm)
    } else {
        handle_kernel_svc(frame, imm)
    }
}

/// User-space SVC: #0 yield, #1 sleep, #3 send, #4 recv.
/// #5 (legacy log) удалён — console пишет через MMIO.
fn handle_user_svc(frame: *mut ExceptionFrame, imm: u64) -> *mut ExceptionFrame {
    match imm {
        0 => crate::sched::yield_current(frame as usize) as *mut ExceptionFrame,
        1 => {
            let ticks = unsafe { (*frame).x0 };
            crate::sched::sleep(ticks, frame as usize) as *mut ExceptionFrame
        }
        3 => handle_user_send(frame as usize) as *mut ExceptionFrame,
        4 => handle_user_recv(frame as usize) as *mut ExceptionFrame,
        6 => handle_user_map(frame as usize) as *mut ExceptionFrame,
        7 => handle_user_restart(frame as usize) as *mut ExceptionFrame,
         // Шаг 22: svc#8 irq_get — IntID из CAP_IRQ токена
        8 => handle_user_irq_get(frame as usize) as *mut ExceptionFrame,
        _ => {
            crate::println!("[U] unknown svc imm={}", imm);
            crate::user::kill_current(frame as usize) as *mut ExceptionFrame
        }
    }
}
   
   /// Kernel SVC: #0..#4. #5 (legacy log) удалён — никем не используется.
fn handle_kernel_svc(frame: *mut ExceptionFrame, imm: u64) -> *mut ExceptionFrame {
    match imm {
        0 => crate::sched::yield_current(frame as usize) as *mut ExceptionFrame,
        1 => {
            let d = unsafe { (*frame).x0 };
            crate::sched::sleep(d, frame as usize) as *mut ExceptionFrame
        }
        2 => {
            unsafe { (*frame).x0 = crate::sched::ticks(); }
            frame
        }
        3 => {
            let cur = crate::config::current_task_id();
            if cur == crate::config::INVALID_TASK { return frame; }
            let dst = unsafe { (*frame).x0 } as usize;
            let tok = unsafe { (*frame).x2 };
            match crate::caps::check_send(cur, tok, dst) {
                crate::caps::SendCheck::Ok => {
                    let msg = unsafe { (*frame).x1 };
                    crate::ipc::send(dst, msg, frame as usize) as *mut ExceptionFrame
                }
                crate::caps::SendCheck::BadToken => {
                    crate::println!("[SVC] denied: task {} svc#3 token={}", cur, tok);
                    unsafe { (*frame).x0 = crate::caps::SVC_ERR; }
                    frame
                }
                crate::caps::SendCheck::BadEndpoint => {
                    crate::println!("[SVC] denied: task {} svc#3 ep={}", cur, dst);
                    unsafe { (*frame).x0 = crate::caps::SVC_ERR; }
                    frame
                }
            }
        }   
        4 => {
            let cur = crate::config::current_task_id();
            if cur == crate::config::INVALID_TASK { return frame; }
            let tok = unsafe { (*frame).x1 };
            if !crate::caps::check(cur, tok, crate::caps::CAP_RECV, crate::caps::RIGHT_EXEC) {
                crate::println!("[SVC] denied: task {} svc #4", cur);
                unsafe {
                    (*frame).x0 = crate::caps::SVC_ERR;
                    (*frame).x2 = 1;
                }
                return frame;
            }
            unsafe { (*frame).x2 = 0; }
            crate::ipc::recv(frame as usize) as *mut ExceptionFrame
        }
        _ => {
            crate::println!("[SVC] unknown imm={}", imm);
            frame
        }
    }
}
   

/// SVC #3 от user-space: send(dst=x0, msg=x1, cap=x2).
/// Шаг 28: если адресат — ramfs (EP_RAMFS), перед постановкой в очередь
/// слово-запрос проверяется: opcode в диапазоне 1..=5, токен CAP_PAGE
/// (биты 47:40) валиден у отправителя, для WRITE — с правом записи.
/// Отказ: x0 = SVC_ERR, сообщение не уходит — ramfs чужой токен не увидит.
fn handle_user_send(frame: usize) -> usize {
    let cur = crate::config::current_task_id();
    if cur == crate::config::INVALID_TASK { return frame; }

    let f = frame as *mut ExceptionFrame;
    let tok = unsafe { (*f).x2 };
    let dst = unsafe { (*f).x0 } as usize;
    let msg = unsafe { (*f).x1 };

    match crate::caps::check_send(cur, tok, dst) {
        crate::caps::SendCheck::Ok => {
            // Шаг 28: gate ramfs — проверка CAP_PAGE до доставки
            if dst == crate::ep::EP_RAMFS {
                let op = msg >> 56;                  // 63:56
                let tok_page = (msg >> 40) & 0xFF;   // 47:40
                if !(1..=6).contains(&op) {
                    crate::println!("[U] svc#3 ramfs: bad opcode {}", op);
                    unsafe { (*f).x0 = crate::caps::SVC_ERR; }
                    return frame;
                }
                let need_write = op == 3 || op == 6; // WRITE и CREATE — модифицирующие операции
                if !crate::caps::check_page(cur, tok_page, need_write) {
                    crate::println!("[U] svc#3 ramfs denied: task {} tok={}",
                                    cur, tok_page);
                    unsafe { (*f).x0 = crate::caps::SVC_ERR; }
                    return frame;
                }
            }
            crate::ipc::send(dst, msg, frame)
        }
        crate::caps::SendCheck::BadToken => {
            crate::println!("[U] svc#3 denied: task {} token={}", cur, tok);
            unsafe { (*f).x0 = crate::caps::SVC_ERR; }
            frame
        }
        crate::caps::SendCheck::BadEndpoint => {
            crate::println!("[U] svc#3 denied: task {} ep={}", cur, dst);
            unsafe { (*f).x0 = crate::caps::SVC_ERR; }
            frame
        }
    }
}

/// Шаг 22: svc#8 irq_get — выдаёт IntID из CAP_IRQ-токена.
/// Токен в x1 (конвенция #4/#6), ответ: IntID в x0, статус в x2
/// (0 = ok, 1 = denied — симметрично svc#4).
/// Отказ не фатален: задача без капы IRQ продолжает работать.
fn handle_user_irq_get(frame: usize) -> usize {
    let cur = crate::config::current_task_id();
    if cur == crate::config::INVALID_TASK { return frame; }
    let f = frame as *mut ExceptionFrame;
    let tok = unsafe { (*f).x1 };
    match crate::caps::irq_resource(cur, tok) {
        Some(intid) => unsafe {
            (*f).x0 = intid;
            (*f).x2 = 0;
        },
        None => unsafe {
            (*f).x0 = crate::caps::SVC_ERR;
            (*f).x2 = 1;
        },
    }
    frame
}

/// SVC #4 от user-space: recv(cap=x1; статус в x2: 0=ok, 1=denied).
fn handle_user_recv(frame: usize) -> usize {
    let cur = crate::config::current_task_id();
    if cur == crate::config::INVALID_TASK { return frame; }

    let f = frame as *mut ExceptionFrame;
    let tok = unsafe { (*f).x1 };

    if !crate::caps::check(cur, tok, crate::caps::CAP_RECV, crate::caps::RIGHT_EXEC) {
        crate::println!("[U] svc#4 denied: task {} token={}", cur, tok);
        unsafe {
            (*f).x0 = crate::caps::SVC_ERR;
            (*f).x2 = 1;
        }
        return frame;
    }

    unsafe { (*f).x2 = 0; }
    crate::ipc::recv(frame)
}

/// Шаг 19c — SVC #6 от user-space: request-mapping.
/// x0 = VA, x1 = токен. PA и размер ядро берёт ИЗ КАПЫ, не от пользователя:
/// токен = «право увидеть именно это устройство, именно такого размера».
/// Успех: маппинг в таблицы вызывающей задачи, x0 не меняем.
/// Отказ: x0 = SVC_ERR, процесс жив (паттерн шага 12).
fn handle_user_map(frame: usize) -> usize {
    let cur = crate::config::current_task_id();
    if cur == crate::config::INVALID_TASK { return frame; }

    let f = frame as *mut ExceptionFrame;
    let va = unsafe { (*f).x0 } as usize;
    let tok = unsafe { (*f).x1 };

    let (pa, size) = match crate::caps::mmio_resource(cur, tok) {
        Some(r) => r,
        None => {
            crate::println!("[SVC] denied: task {} svc #6 (token {})", cur, tok);
            unsafe { (*f).x0 = crate::caps::SVC_ERR; }
            return frame;
        }
    };

    if va % 0x1000 != 0 {
        crate::println!("[MMIO] svc#6 denied: task {} VA not page-aligned", cur);
        unsafe { (*f).x0 = crate::caps::SVC_ERR; }
        return frame;
    }

    let pt = crate::sched::pt_of(cur);
    if pt.0 == 0 {
        crate::println!("[MMIO] svc#6 denied: task {} has no tables", cur);
        unsafe { (*f).x0 = crate::caps::SVC_ERR; }
        return frame;
    }

    // Маппим весь ресурс постранично: cap.size = 0x1000 → одна страница,
    // но код честен и для многостраничных устройств этапа 2.
    let mut off: usize = 0;
    while off < size as usize {
        if !crate::arch::aarch64::mmu::user_map_device_task(pt, va + off, (pa as usize) + off) {
            crate::println!("[MMIO] svc#6 denied: task {} guard rejected VA={:#x} PA={:#x}",
                            cur, va + off, pa as usize + off);
            unsafe { (*f).x0 = crate::caps::SVC_ERR; }
            return frame;
        }
        off += 0x1000;
    }
    crate::println!("[MMIO] svc#6: task {} map VA={:#x} PA={:#x} OK ({} pages)",
                    cur, va, pa, off / 0x1000);
    frame
}

/// Шаг 20b — SVC #7: restart. ABI: x0 = event (REASON<<8|task),
/// x1 = токен CAP_SUP. Ядро маскирует id, проверяет капу и реестр.
/// Успех: x0 = 0. Отказ: x0 = SVC_ERR, супервизор жив.
fn handle_user_restart(frame: usize) -> usize {
    let cur = crate::config::current_task_id();
    if cur == crate::config::INVALID_TASK { return frame; }

    let f = frame as *mut crate::arch::aarch64::exception::ExceptionFrame;
    let tok = unsafe { (*f).x1 };

    if !crate::caps::check(cur, tok, crate::caps::CAP_SUP, crate::caps::RIGHT_EXEC) {
        crate::println!("[U] svc#7 denied: task {} token={}", cur, tok);
        unsafe { (*f).x0 = crate::caps::SVC_ERR; }
        return frame;
    }

    let ev = unsafe { (*f).x0 };
    let r = crate::supervisor::restart(ev);
    unsafe { (*f).x0 = r; }
    frame
}