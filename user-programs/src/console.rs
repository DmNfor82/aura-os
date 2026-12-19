#![no_std]
#![no_main]
// console.rs — порт BLOB_CONSOLE_UART 1:1. Линк 0x200000000,
// запуск на CONSOLE_CODE_VA = 0x200020000 — код PIC, ветвления относительные.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x0, #4, lsl #16",  // w 0: 0xD2A00080
            "movk x0, #2, lsl #32",  // w 1: 0xF2C00040 → x0 = 0x200040000
            "mov x1, #1",            // w 2: 0xD2800021 токен MMIO (слот 1)
            "svc #6",                // w 3: 0xD40000C1 → маппинг UART
            "mov x1, #0",            // w 4: 0xD2800001 recv-токен, не наследовать от svc#6
            "1:",
            "svc #4",                // w 5: 0xD4000081 recv → x0 = msg  ← цель b -14
            "movz x3, #4, lsl #16",  // w 6: 0xD2A00083
            "movk x3, #2, lsl #32",  // w 7: 0xF2C00043 → x3 = 0x200040000
            "add x1, x0, #48",       // w 8: 0x9100C001 → ASCII-символ
            "2:",
            "ldrb w2, [x3, #24]",    // w 9: 0x39406062 ← FR
            "tbz w2, #5, 3f",        // w10: 0x36280042 → word 12
            "b 2b",                  // w11: 0x17FFFFFE → word 9
            "3:",
            "strb w1, [x3]",         // w12: 0x39000061 → DR
            "mov x1, #10",           // w13: 0xD2800141 '\n'
            "4:",
            "ldrb w2, [x3, #24]",    // w14: 0x39406062
            "tbz w2, #5, 5f",        // w15: 0x36280042 → word 17
            "b 4b",                  // w16: 0x17FFFFFE → word 14
            "5:",
            "strb w1, [x3]",         // w17: 0x39000061
            "mov x1, #0",            // w18: 0xD2800001 восстановить recv-токен
            "b 1b",                  // w19: 0x17FFFFF2 → word 5
            options(nomem, noreturn)
        );
    }
}