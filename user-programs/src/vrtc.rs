#![no_std]
#![no_main]
// vrtc.rs — драйвер PL031 RTC (шаг 26): второй владелец линии.
// slot 0 = CAP_RECV, slot 1 = CAP_MMIO (RTC), slot 2 = CAP_IRQ,
// slot 3 = CAP_MMIO (UART — печать события).
// RTC в QEMU virt: MMIO 0x09010000, SPI 2 → IntID 34 (проверен в run111).
// Прерывание — alarm: RTCDR достигает RTCMR → RIS bit0 → GIC → ядро
// будит владельца линии 34. Цикл: program alarm → recv → на событие
// печать 'T' в UART → перезапрограммировать alarm → ICR.
// IntID — из капы (svc#8), не константа: та же модель, что virq.
// Шаг 26 (комментарий устарел): «RTCIMSC трогает сам драйвер» — нет:
// модель зеркальна шагу 22c (UART RX): init-запись IMSC=1 у владельца,
// дальше единственный писатель IMSC — ядро: маска RTCIMSC до EOI
// (rtc_mask_alarm в irq.rs), размаска на тике (rtc_rearm_check).
// Шаг Б: порядок MR → ICR. Пока MR в прошлом, условие match истинно:
// ICR снимает RIS лишь до границы секунды QEMU, дальше RIS
// ре-ассертится — при размаске на тике это дубликат alarm (пачки «T»
// run118/119/121). MR в будущее первым: после ICR уровень в нуле
// навсегда, до следующего alarm.

use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            // x3 = 0x200040000 (VA RTC), x8 = 0x200040000 (VA UART)
            "movz x3, #4, lsl #16",
            "movk x3, #2, lsl #32",
            "mov x0, x3",
            "mov x1, #1",             // токен MMIO RTC (слот 1)
            "svc #6",                 // маппинг RTC
            "movz x8, #5, lsl #16",
            "movk x8, #2, lsl #32",
            "mov x0, x8",
            "mov x1, #3",             // токен MMIO UART (слот 3)
            "svc #6",                 // маппинг UART
            // Включить RTC: RTCCR |= 1
            "ldrb w4, [x3, #12]",
            "orr w4, w4, #1",
            "strb w4, [x3, #12]",
            // ICR-страховка до размаски: снять возможный pending
            "mov w4, #1",
            "str w4, [x3, #28]",      // RTCICR = bit0
            // Alarm: RTCMR = RTCDR + 5 (PL031 считает секунды)
            "ldr w4, [x3]",           // RTCDR
            "add w4, w4, #5",
            "str w4, [x3, #4]",       // RTCMR
            // Размаска: RTCIMSC = bit0
            "mov w4, #1",
            "str w4, [x3, #16]",      // RTCIMSC
            // IntID из капы (слот 2)
            "mov x1, #2",
            "svc #8",                 // x0 = IntID (34 из манифеста)
            "mov x7, x0",             // x7 = наш IntID
            "mov x1, #0",             // токен CAP_RECV (слот 0)
            // Основной цикл
            "1:",
            "svc #4",                 // recv → x0 = IntID события
            "cmp x0, x7",             // привязка — данные, не константа
            "b.ne 1b",
            // Лампа: печать 'T' в UART
            "mov w5, #0x54",
            "strb w5, [x8]",
            // Шаг Б: MR — ДО ICR. RTCMR = RTCDR + 5 — сначала в будущее:
            // после ICR условие match уже ложно, RIS не ре-ассертится
            "ldr w4, [x3]",
            "add w4, w4, #5",
            "str w4, [x3, #4]",       // RTCMR = RTCDR + 5
            // ICR — последним: снять уровень alarm (RIS уже не вернётся)
            "mov w4, #1",
            "str w4, [x3, #28]",      // RTCICR = bit0
            "b 1b",
            options(noreturn)
        );
    }
}