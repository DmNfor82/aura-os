#![no_std]
#![no_main]
// ta.rs — порт task_a 1:1 в user-space (шаг 27). Линк 0x200000000,
// запуск на TA_CODE_VA = 0x2000E0000 — код PIC.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x19, #1",          // w 0: n = 1
            "movz x20, #10",         // w 1: константа 10
            "0:",
            "mov x0, #1",            // w 2: 0xD2800020 EP_B
            "mov x1, x19",           // w 3: msg = n
            "mov x2, #0",            // w 4: 0xD2800002 cap slot 0 (SEND → ep 1)
            "svc #3",                // w 5: 0xD4000061
            "mov x0, #3",            // w 6: 0xD2800060 EP_CONSOLE
            "udiv x1, x19, x20",     // w 7: n/10
            "msub x1, x1, x20, x19", // w 8: x1 = n % 10
            "mov x2, #3",            // w 9: 0xD2800062 cap slot 3 (SEND → ep 3)
            "svc #3",                // w10: 0xD4000061
            "mov x0, #2",            // w11: 0xD2800040 sleep 2 тика
            "svc #1",                // w12: 0xD4000041
            "add x19, x19, #1",      // w13: n += 1
            "svc #0",                // w14: 0xD4000001 yield
            "b 0b",                  // w15: 0x17FFFFF1 → word 0
            options(nomem, noreturn)
        );
    }
}