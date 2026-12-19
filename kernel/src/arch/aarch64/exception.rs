/* ============================================================
src/arch/aarch64/exception.rs — диспетчер не-SVC исключений.
SVC обрабатываются в sync.rs ДО этого файла: сюда приходят
только kernel-fault'ы (abort, BRK, WFI/WFE, illegal state).
============================================================ */

use crate::config::current_task_id;

#[repr(C)]
pub struct ExceptionFrame {
    pub x0: u64, pub x1: u64,
    pub x2: u64, pub x3: u64,
    pub x4: u64, pub x5: u64,
    pub x6: u64, pub x7: u64,
    pub x8: u64, pub x9: u64,
    pub x10: u64, pub x11: u64,
    pub x12: u64, pub x13: u64,
    pub x14: u64, pub x15: u64,

    pub x16: u64, pub x17: u64,
    pub x18: u64, pub x19: u64,
    pub x20: u64, pub x21: u64,
    pub x22: u64, pub x23: u64,
    pub x24: u64, pub x25: u64,
    pub x26: u64, pub x27: u64,
    pub x28: u64, pub x29: u64,
    pub x30: u64, pub _pad: u64,

    pub elr: u64,
    pub spsr: u64,
    pub orig_sp: u64,
}

const EC_UNKNOWN: u64 = 0x00;
const EC_WFI_WFE: u64 = 0x01;
const EC_SVC_A64: u64 = 0x15;
const EC_IABORT_LOWER: u64 = 0x20;
const EC_IABORT_CUR: u64 = 0x21;
const EC_PC_ALIGN: u64 = 0x22;
const EC_DABORT_LOWER: u64 = 0x24;
const EC_DABORT_CUR: u64 = 0x25;
const EC_SP_ALIGN: u64 = 0x26;
const EC_ILL_STATE: u64 = 0x2F;
const EC_BRK: u64 = 0x3C;

fn classify(ec: u64) -> &'static str {
    match ec {
        EC_UNKNOWN => "Unknown",
        EC_WFI_WFE => "WFI/WFE trapped",
        EC_SVC_A64 => "SVC (A64) — must be handled in sync.rs",
        EC_IABORT_LOWER => "Instruction Abort, lower EL",
        EC_IABORT_CUR => "Instruction Abort, current EL",
        EC_PC_ALIGN => "PC alignment fault",
        EC_DABORT_LOWER => "Data Abort, lower EL",
        EC_DABORT_CUR => "Data Abort, current EL",
        EC_SP_ALIGN => "SP alignment fault",
        EC_ILL_STATE => "Illegal Execution State",
        EC_BRK => "BRK instruction",
        _ => "Unknown class",
    }
}

fn fault_cause(esr: u64) -> (&'static str, u64, u64) {
    let wnr = (esr >> 6) & 1;
    let dfsc = esr & 0x3F;
    let why = match dfsc {
        0x04..=0x07 => "translation fault",
        0x08..=0x0B => "access flag fault",
        0x0C..=0x0F => "permission fault",
        0x21 => "alignment fault",
        0x22 => "external abort",
        _ => "other",
    };
    (why, dfsc, wnr)
}

fn halt() -> ! {
    unsafe { core::arch::asm!("msr daifset, #2"); }
    loop { core::hint::spin_loop(); }
}

pub fn dispatch(frame: *const ExceptionFrame) -> ! {
    let f = unsafe { &*frame };

    let esr: u64;
    let far: u64;
    unsafe {
        core::arch::asm!("mrs {}, esr_el1", out(reg) esr);
        core::arch::asm!("mrs {}, far_el1", out(reg) far);
    }

    let ec = (esr >> 26) & 0x3F;

    crate::println!("ESR={:#018x}", esr);
    crate::println!("[EXCEPTION] {} (EC={:#04x})", classify(ec), ec);
    crate::println!("  FAR={:#018x} ELR={:#018x}", far, f.elr);

    match ec {
        EC_DABORT_CUR | EC_DABORT_LOWER
        | EC_IABORT_CUR | EC_IABORT_LOWER => {
            let (why, dfsc, wnr) = fault_cause(esr);
            crate::println!(
                "  cause: {} (DFSC={:#04x}), {}",
                why, dfsc,
                if wnr == 1 { "write" } else { "read" }
            );
        }
        _ => {}
    }

    crate::println!("  task {}", current_task_id());
    crate::println!("kernel policy: halt");
    halt();
}

