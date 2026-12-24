//! src/intruder.rs — шаг 30: негативная проба гейтвея ramfs (CAP_PAGE).
//! Гранты: SEND ep4 (слот 0), MMIO UART (слот 1).
//! Проба: слово-запрос OPEN (op=1) fd=3 с подделанным токеном CAP_PAGE=3
//! в битах 47:40. У задачи НЕТ капы в слоте 3 (shared_client=false),
//! гейтвей обязан ответить SVC_ERR, НЕ доставив запрос ramfs.
//! Лампа: 'R' — denied (норма); '!' — гейтвей пропустил чужой токен (дыра!).
//! Далее — вечный yield-цикл: задача жива, фон не трогаем.

#![no_std]
#![no_main]


use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub unsafe extern "C" fn _start() -> ! {
    core::arch::asm!(
        // --- пролог: MMIO-маппинг UART (svc#6, из гранта слота 1) ---
        "movz x0, #0x4, lsl #16",       // 0x40000
        "movk x0, #0x2, lsl #32",       // 0x2_00040000
        "mov  x1, #1",                  // капа MMIO: слот 1
        "svc  #6",

        // --- проба: word-запрос OPEN fd=3, токен CAP_PAGE=3 (подделка) ---
        "mov  x0, #1",
        "lsl  x0, x0, #56",             // op=1 (OPEN) в битах 63:56
        "mov  x1, #3",
        "lsl  x1, x1, #48",
        "orr  x0, x0, x1",              // fd=3 в битах 51:48
        "mov  x1, #3",
        "lsl  x1, x1, #40",
        "orr  x0, x0, x1",              // токен=3 в битах 47:40 — капы НЕТ
        // len (биты 23:8) = 0

        // --- svc#3: send на ramfs (ep 4) ---
        "mov  x1, x0",                  // msg — собранное слово
        "mov  x0, #4",                  // ep 4 = ramfs
        "mov  x2, #0",                  // капа SEND: слот 0 (грант есть)
        "svc  #3",                      // ответ в x0

        // --- разбор ответа ---
        "cmp  x0, #2",                  // SVC_ERR = denied
        "b.eq 5f",
        "mov  w0, #0x21",               // '!' — гейтвей ПРОПУСТИЛ чужой токен
        "b    6f",
        "5:",
        "mov  w0, #0x52",               // 'R' — denied, норма
        "6:",
        "bl   91f",                     // putc

        // --- вечный цикл: задача жива, фон не меняет ---
        "10:",
        "svc  #0",                      // yield
        "b    10b",

        // --- sub: putc (x0 = символ) через MMIO UART ---
        "91:",
        "movz x9, #0x4, lsl #16",   // UART VA
        "movk x9, #0x2, lsl #32",
        "1:",
        "ldr  w10, [x9, #0x18]",        // FR
        "tbz  w10, #5, 2f",             // TXFF=0 → свободно
        "b    1b",
        "2:",
        "strb w0, [x9]",
        "ret",
        options(noreturn)
    );
    unreachable!()
}