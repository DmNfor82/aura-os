#![no_std]
#![no_main]
// console.rs — шаг 29: эхо + 'D'-проба (OPEN fd=5 → EBADF) + hello-цикл
// (WRITE "hello-world" → READ → сверка → 'H'/'X') + шаг 31: CREATE-проба
// (CREATE → fd 4, WRITE/READ "step31" → сверка → 'C'/'X', CREATE-фейл → 'N').
// Протокол ramfs v1.2. Слоты консоли: 0=RECV, 1=MMIO UART, 2=SEND→EP_RAMFS(4),
// 3=CAP_PAGE (спавн). Линк 0x200000000, запуск CONSOLE_CODE_VA=0x200020000.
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
            // --- шаг 31: CREATE → fd=4, WRITE/READ "step31" → 'C'/'X' ---
            "mov x1, #6",                // w97  op=6 (CREATE)
            "lsl x1, x1, #56",           // w98
            "lsl x9, x20, #40",          // w99  токен = владелец нового fd
            "orr x1, x1, x9",            // w100
            "mov x0, x21",               // w101
            "mov x2, x19",               // w102
            "svc #3",                    // w103
            "50:",
            "mov x1, xzr",               // w104
            "svc #4",                    // w105
            "lsr x9, x0, #56",           // w106  статус
            "cbnz x9, 70f",              // w107 → 'N'
            "cmp x0, #4",                // w108  value = fd 4?
            "b.ne 70f",                  // w109 → 'N'
            // WRITE fd=4 len=6 "step31"
            "movz x9, #0x7473",          // w110  "st"
            "movk x9, #0x6570, lsl #16", // w111  "ep"
            "movk x9, #0x3133, lsl #32", // w112  "31"
            "str x9, [x23]",             // w113
            "mov x1, #3",                // w114  op=3 (WRITE)
            "lsl x1, x1, #56",           // w115
            "mov x9, #4",                // w116  fd=4
            "lsl x9, x9, #48",           // w117
            "orr x1, x1, x9",            // w118
            "lsl x9, x20, #40",          // w119
            "orr x1, x1, x9",            // w120
            "mov x9, #6",                // w121  len=6
            "lsl x9, x9, #8",            // w122
            "orr x1, x1, x9",            // w123
            "mov x0, x21",               // w124
            "mov x2, x19",               // w125
            "svc #3",                    // w126
            "51:",
            "mov x1, xzr",               // w127
            "svc #4",                    // w128
            "cmp x0, #6",                // w129  ответ WRITE = len 6
            "b.eq 52f",                  // w130 → w132
            "bl 90f",                    // w131
            "b 51b",                     // w132→w127 (хм: см. примечание ниже)
            "52:",
            // READ fd=4 len=6
            "mov x1, #2",                // w133  op=2 (READ)
            "lsl x1, x1, #56",           // w134
            "mov x9, #4",                // w135
            "lsl x9, x9, #48",           // w136
            "orr x1, x1, x9",            // w137
            "lsl x9, x20, #40",          // w138
            "orr x1, x1, x9",            // w139
            "mov x9, #6",                // w140  len=6
            "lsl x9, x9, #8",            // w141
            "orr x1, x1, x9",            // w142
            "mov x0, x21",               // w143
            "mov x2, x19",               // w144
            "svc #3",                    // w145
            "53:",
            "mov x1, xzr",               // w146
            "svc #4",                    // w147
            "cmp x0, #6",                // w148
            "b.eq 54f",                  // w149 → w151
            "bl 90f",                    // w150
            "b 53b",                     // w151→w146 (см. примечание ниже)
            "54:",
            // сверка данных: 6 байт = 4 + 2 (хвост от str x9 — нули)
            "ldr x9, [x23]",             // w151
            "movz x10, #0x7473",         // w152
            "movk x10, #0x6570, lsl #16",// w153
            "movk x10, #0x3133, lsl #32",// w154
            "cmp x9, x10",               // w155
            "b.ne 71f",                  // w156 → 'X'
            "ldrh w9, [x23, #6]",        // w157  байты 6..7 = 0
            "cbnz w9, 71f",              // w158 → 'X'
            "mov x1, #0x43",             // w159  'C'
            "b 72f",                     // w160 → w163
            "70:",
            "mov x1, #0x4E",             // w161  'N' — CREATE провалился
            "b 72f",                     // w162
            "71:",
            "mov x1, #0x58",             // w163? — см. примечание по нумерации
            "72:",
            "bl 91f",                    // печать лампы
            // --- исходный эхо-цикл ---
            "42:",
            "mov x1, xzr",               // recv
            "svc #4",
            "bl 90f",
            "b 42b",                     // ← канарейка: позиция см. ниже
            "90:",
            "add x1, x0, #48",           // → ASCII
            "bl 91f",
            "ret",
            "91:",
            "30:",
            "ldrb w2, [x22, #24]",       // FR
            "tbz w2, #5, 31f",
            "b 30b",
            "31:",
            "strb w1, [x22]",            // DR
            "mov x1, #10",               // '\n'
            "32:",
            "ldrb w2, [x22, #24]",
            "tbz w2, #5, 33f",
            "b 32b",
            "33:",
            "strb w1, [x22]",
            "ret",
            options(noreturn)
        );
    }
}