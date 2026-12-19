#![no_std]
#![no_main]
// tb.rs — порт task_b 1:1 в user-space (шаг 27). Линк 0x200000000,
// запуск на TB_CODE_VA = 0x200100000 — код PIC.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x20, #10",         // w 0: константа 10
            "0:",
            "mov x1, #1",            // w 1: 0xD2800021 recv-токен (slot 1)
            "svc #4",                // w 2: 0xD4000081 → x0 = m
            "mov x19, x0",           // w 3: сохранить m
            "mov x0, #3",            // w 4: 0xD2800060 EP_CONSOLE
            "udiv x1, x19, x20",     // w 5: m/10
            "msub x1, x1, x20, x19", // w 6: x1 = m % 10
            "mov x2, #3",            // w 7: 0xD2800062 cap slot 3 (SEND → ep 3)
            "svc #3",                // w 8: 0xD4000061
            "svc #0",                // w 9: 0xD4000001 yield
            "b 0b",                  // w10: 0x17FFFFF6 → word 0
            options(nomem, noreturn)
        );
    }
}