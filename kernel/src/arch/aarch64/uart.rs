// src/arch/aarch64/uart.rs
use core::arch::asm;
use core::fmt::{self, Write};

use crate::config::UART_BASE;


/* Шаг 13c: вывод в UART — общая структура двух ядер. Без замка
   два ядра, печатающие одновременно, перемешивают байты и ломают
   FR/DR-протокол. Замок сериализует вывод целиком (строка целиком
   под замком — лог читаем построчно). */

// Смещения регистров PL011
const DR: u64 = 0x000;      //данные
const FR: u64 = 0x018;      //флаги состояния
const CR: u64 = 0x030;      //управление
const IMSC: u64 = 0x038;    //маска прерываний
const ICR: u64 = 0x044;     //сброс активных прерываний

//для регистра FR
const FR_TXFF: u32 = 1 << 5; // bit5 - передача переполненна
const FR_BUSY: u32 = 1 << 3; // bit3 = BUSSY

#[inline]
fn mmio_read(offset: u64) -> u32 {
    unsafe { core::ptr::read_volatile((UART_BASE + offset as usize) as *const u32) }
}

#[inline]
fn mmio_write(offset: u64, value: u32) {
    unsafe { core::ptr::write_volatile((UART_BASE + offset as usize) as *mut u32, value) }
}

#[no_mangle]
pub extern "C" fn uart_init() {
    mmio_write(IMSC, 0x0000_0000); // все прерывания UART выключены
    mmio_write(ICR,  0x0000_07FF); // сбросить активные прерывания
    mmio_write(CR,   0x0000_0300); // TXE | RXE
    mmio_write(CR,   0x0000_0301); // + UARTEN — включили
}

fn uart_send_byte(b: u8) {
    // Ждём, пока FIFO не освободится
    while mmio_read(FR) & FR_TXFF != 0 { unsafe{ asm!("nop"); } }
    mmio_write(DR, b as u32);
    // Дождаться фактического ухода символа (аккуратно для вывода после
    // аппаратного сброса и при отладке паник)
    while mmio_read(FR) & FR_BUSY != 0 { unsafe { asm!("nop"); } }
}

pub struct UartConsole;
pub static mut CONSOLE: UartConsole = UartConsole;


/* Строка атомарна: замок держится на ВСЁ write_fmt (все куски
   форматирования), а не на отдельный write_str. Баг №18. */
   impl fmt::Write for UartConsole {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' { uart_send_byte(b'\r'); }
            uart_send_byte(b);
        }
        Ok(())
    }
}

#[doc(hidden)]

pub fn print(args: core::fmt::Arguments) {
    // Получаем сохранённое состояние DAIF через lock()
    let daif = crate::lock::UART_LOCK.lock();
    
    // Выполняем запись в UART
    unsafe { (&mut *core::ptr::addr_of_mut!(CONSOLE)).write_fmt(args).ok(); }
    
    // Восстанавливаем сохранённое состояние через unlock()
    crate::lock::UART_LOCK.unlock(daif);
}

// Макросы печати для всего ядра
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {
        $crate::arch::aarch64::uart::print(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($fmt:expr) => { $crate::print!(concat!($fmt, "\n")) };
    ($fmt:expr, $($arg:tt)*) => {
        $crate::print!(concat!($fmt, "\n"), $($arg)*)
    };
}