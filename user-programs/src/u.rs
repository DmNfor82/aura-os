//u.rs
#![no_std]
#![no_main]
// u.rs — порт BLOB_U 1:1. Линк-VA совпадает с USER_CODE_VA = 0x200000000.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "0:",
            // ── denied по token=99 (dst=console, cap невалиден) ──
            "mov x0, #3",            // w 0: 0xD2800060 dst = console
            "mov x2, #99",           // w 1: 0xD2800C62 bad token
            "mov x1, #1",            // w 2: 0xD2800021 msg
            "svc #3",                // w 3: 0xD4000061 → denied: token=99
            // ── svc#6 с мусорным токеном → отказ, процесс жив ──
            "movz x0, #4, lsl #16",  // w 4: 0xD2A00080
            "movk x0, #2, lsl #32",  // w 5: 0xF2C00040 → x0 = 0x200040000
            "mov x1, #99",           // w 6: 0xD2800C61 bad token
            "svc #6",                // w 7: 0xD40000C1 → denied: token 99
            // ── denied по endpoint (cap валиден, dst=B не разрешён) ──
            "mov x0, #1",            // w 8: 0xD2800020 dst = B (WRONG)
            "mov x1, #7",            // w 9: 0xD28000E1 msg marker = 7
            "mov x2, #0",            // w10: 0xD2800002 cap = slot 0 (valid)
            "svc #3",                // w11: 0xD4000061 → denied: ep=1
            // ── три ok-send в console ──
            "mov x0, #3",            // w12
            "mov x1, #1",            // w13
            "svc #3",                // w14 → ok, '1'
            "mov x0, #3",            // w15
            "mov x1, #2",            // w16
            "svc #3",                // w17 → ok, '2'
            "mov x0, #3",            // w18
            "mov x1, #3",            // w19
            "svc #3",                // w20 → ok, '3'
            // ── yield, sleep, loop ──
            "svc #0",                // w21: yield
            "mov x0, #5",            // w22: sleep 5
            "svc #1",                // w23: sleep
            "b 0b",                  // w24: 0x17FFFFE8 → word 0
            options(nomem, noreturn)
        );
    }
}