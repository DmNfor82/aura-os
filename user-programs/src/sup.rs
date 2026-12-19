//sup.rs
#![no_std]
#![no_main]
// sup.rs — порт BLOB_SUP 1:1. Запуск на SUP_CODE_VA = 0x200080000 (PIC).
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "0:",
            "mov x1, #0",     // w0: 0xD2800001 recv-токен (slot 0)
            "svc #4",         // w1: 0xD4000081 recv → x0 = event, x2 = статус
            "1:",
            "cbnz x2, 1b",    // w2: 0xB5000002 → сам на себя (denied → супервизор крутится)
            "mov x1, #1",     // w3: 0xD2800021 токен CAP_SUP (slot 1)
            "svc #7",         // w4: 0xD40000E1 restart(event)
            "b 0b",           // w5: 0x17FFFFFB → word 0
            options(nomem, noreturn)
        );
    }
}