#![no_std]
#![no_main]
// m.rs — порт BLOB_M 1:1. Пишет 'A' в UART VA, которого в её таблицах нет
// → Data Abort lower EL → kill_current → kernel alive.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x3, #4, lsl #16",  // w0: 0xD2A00083
            "movk x3, #2, lsl #32",  // w1: 0xF2C00043 → x3 = 0x200040000
            "0:",
            "movz w0, #0x41",        // w2: 0x52800820 → 'A'
            "strb w0, [x3]",         // w3: 0x39000060 → Data Abort
            "b 0b",                  // w4: 0x17FFFFFE → word 2 (недостижимо: fault убивает)
            options(nomem, noreturn)
        );
    }
}