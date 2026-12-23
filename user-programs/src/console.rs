#![no_std]
#![no_main]
// console.rs — шаг 29: эхо + 'D'-проба (OPEN fd=5 → EBADF) + hello-цикл
// (WRITE "hello-world" → READ → сверка → 'H'/'X'). Протокол ramfs v1.1.
// Слоты консоли: 0=RECV, 1=MMIO UART, 2=SEND→EP_RAMFS(4), 3=CAP_PAGE (спавн).
// Линк 0x200000000, запуск CONSOLE_CODE_VA=0x200020000 — код PIC.
use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x0, #4, lsl #16",      // w 0
            "movk x0, #2, lsl #32",      // w 1  x0 = 0x200040000
            "mov x1, #1",                // w 2  токен MMIO (слот 1)
            "svc #6",                    // w 3  маппинг UART
            "mov x19, #2",               // w 4  SEND-токен → ep 4 (слот 2)
            "mov x20, #3",               // w 5  CAP_PAGE-токен (слот 3)
            "mov x21, #4",               // w 6  EP_RAMFS
            "movz x22, #4, lsl #16",     // w 7
            "movk x22, #2, lsl #32",     // w 8  x22 = UART VA
            "movz x23, #5, lsl #16",     // w 9
            "movk x23, #2, lsl #32",     // w10  x23 = общая страница (клиент VA)
            // --- 'D'-проба: OPEN fd=5 → ожидаем EBADF ---
            "mov x1, #1",                // w11  op=1 (OPEN)
            "lsl x1, x1, #56",           // w12
            "movz x9, #5",               // w13  fd=5 (не существует)
            "lsl x9, x9, #48",           // w14
            "orr x1, x1, x9",            // w15
            "lsl x9, x20, #40",          // w16  токен CAP_PAGE в 47:40
            "orr x1, x1, x9",            // w17
            "mov x0, x21",               // w18  dst = EP_RAMFS
            "mov x2, x19",               // w19  токен SEND
            "svc #3",                    // w20
            "21:",
            "mov x1, xzr",               // w21  recv-токен (слот 0)
            "svc #4",                    // w22
            "movz x9, #2",               // w23  EBADF: статус 2, значение 0
            "lsl x9, x9, #56",           // w24
            "cmp x0, x9",                // w25
            "b.eq 22f",                  // w26 → w29
            "bl 90f",                    // w27  чужое слово — эхо цифры
            "b 21b",                     // w28 → w21
            "22:",
            "mov x1, #0x44",             // w29  'D'
            "bl 91f",                    // w30
            // --- hello: WRITE "hello-world" (len=11) ---
            "movz x9, #0x6568",          // w31  "he"
            "movk x9, #0x6C6C, lsl #16", // w32  "ll"
            "movk x9, #0x2D6F, lsl #32", // w33  "o-"
            "movk x9, #0x6F77, lsl #48", // w34  "wo"
            "str x9, [x23]",             // w35
            "movz x9, #0x6C72",          // w36  'r','l'
            "strh w9, [x23, #8]",        // w37
            "mov x9, #0x64",             // w38  'd'
            "strb w9, [x23, #10]",       // w39
            "mov x1, #3",                // w40  op=3 (WRITE)
            "lsl x1, x1, #56",           // w41
            "movz x9, #3",               // w42  fd=3 (scratch)
            "lsl x9, x9, #48",           // w43
            "orr x1, x1, x9",            // w44
            "lsl x9, x20, #40",          // w45
            "orr x1, x1, x9",            // w46
            "movz x9, #11",              // w47  len=11
            "lsl x9, x9, #8",            // w48
            "orr x1, x1, x9",            // w49
            "mov x0, x21",               // w50
            "mov x2, x19",               // w51
            "svc #3",                    // w52
            "23:",
            "mov x1, xzr",               // w53
            "svc #4",                    // w54
            "cmp x0, #11",               // w55  ответ WRITE = len 11
            "b.eq 24f",                  // w56 → w59
            "bl 90f",                    // w57
            "b 23b",                     // w58 → w53
            "24:",
            // --- READ fd=3 len=11 ---
            "mov x1, #2",                // w59  op=2 (READ)
            "lsl x1, x1, #56",           // w60
            "movz x9, #3",               // w61
            "lsl x9, x9, #48",           // w62
            "orr x1, x1, x9",            // w63
            "lsl x9, x20, #40",          // w64
            "orr x1, x1, x9",            // w65
            "movz x9, #11",              // w66
            "lsl x9, x9, #8",            // w67
            "orr x1, x1, x9",            // w68
            "mov x0, x21",               // w69
            "mov x2, x19",               // w70
            "svc #3",                    // w71
            "25:",
            "mov x1, xzr",               // w72
            "svc #4",                    // w73
            "cmp x0, #11",               // w74
            "b.eq 26f",                  // w75 → w78
            "bl 90f",                    // w76
            "b 25b",                     // w77 → w72
            "26:",
            // --- сверка данных ---
            "ldr x9, [x23]",             // w78
            "movz x10, #0x6568",         // w79
            "movk x10, #0x6C6C, lsl #16",// w80
            "movk x10, #0x2D6F, lsl #32",// w81
            "movk x10, #0x6F77, lsl #48",// w82
            "cmp x9, x10",               // w83
            "b.ne 40f",                  // w84 → w95 ('X')
            "ldrh w9, [x23, #8]",        // w85
            "movz w10, #0x6C72",         // w86
            "cmp w9, w10",               // w87
            "b.ne 40f",                  // w88
            "ldrb w9, [x23, #10]",       // w89
            "mov w10, #0x64",            // w90
            "cmp w9, w10",               // w91
            "b.ne 40f",                  // w92
            "mov x1, #0x48",             // w93  'H'
            "b 41f",                     // w94 → w96
            "40:",
            "mov x1, #0x58",             // w95  'X'
            "41:",
            "bl 91f",                    // w96
            // --- исходный эхо-цикл ---
            "42:",
            "mov x1, xzr",               // w97
            "svc #4",                    // w98
            "bl 90f",                    // w99
            "b 42b",                     // w100 → w97  ← канарейка (100): 0x17FFFFFD
            "90:",
            "add x1, x0, #48",           // w101 → ASCII
            "bl 91f",                    // w102
            "ret",                       // w103
            "91:",
            "30:",
            "ldrb w2, [x22, #24]",       // w104 FR
            "tbz w2, #5, 31f",           // w105 → w107
            "b 30b",                     // w106 → w104
            "31:",
            "strb w1, [x22]",            // w107 DR
            "mov x1, #10",               // w108 '\n'
            "32:",
            "ldrb w2, [x22, #24]",       // w109
            "tbz w2, #5, 33f",           // w110 → w112
            "b 32b",                     // w111 → w109
            "33:",
            "strb w1, [x22]",            // w112
            "ret",                       // w113
            options(noreturn)
        );
    }
}