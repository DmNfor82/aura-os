// ramfs.rs — файловый сервис (шаг 28). slot 0 = CAP_RECV, slot 1 = SEND→console.
// Протокол v1.1: слово-запрос (x1 при svc#3 на EP_RAMFS):
//   63:56 opcode (1=OPEN,2=READ,3=WRITE,4=STAT,5=CLOSE), 55:48 fd,
//   47:40 токен CAP_PAGE (проверен ядром до доставки), 39:24 offset, 23:8 len.
// Ответ (x1 при svc#3 на EP_CONSOLE): 63:56 статус (0=OK,1=EINVAL,2=EBADF,3=EACCES),
//   55:0 значение (размер файла / длина переданного).
// Данные — через общую страницу: у ramfs VA SHARED_RAMFS_VA.
// Состояние: data-фрейм RAMFS_DATA_VA: [0..8) = scratch_len (u64),
//   [8..4096) = содержимое scratch. Файлы 0..2 — RO-заглушки (size 0), v1.
// Init: единственный писатель scratch_len — ramfs; обнуляем при старте,
//   полагаться на .bss нельзя (user.ld NOLOAD).
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_: &PanicInfo) -> ! { loop { core::hint::spin_loop(); } }

#[no_mangle]
pub extern "C" fn _start() -> ! {
    unsafe {
        asm!(
            "movz x20, #0x15, lsl #16",
            "movk x20, #2, lsl #32",      // x20 = 0x200150000 — data-фрейм
            "movz x21, #0x16, lsl #16",
            "movk x21, #2, lsl #32",      // x21 = 0x200160000 — общая страница
            "mov x22, #3",                // x22 = EP_CONSOLE
            "mov x23, #1",                // x23 = токен SEND (слот 1)
            "str xzr, [x20]",             // scratch_len = 0
            "10:",                        // loop
            "mov x1, xzr",                // recv: токен slot 0
            "svc #4",                     // x0 = слово-запрос
            "lsr x10, x0, #56",           // op
            "ubfx x11, x0, #48, #8",      // fd
            "ubfx x13, x0, #24, #16",     // offset
            "ubfx x14, x0, #8, #16",      // len
            "cmp x10, #1",
            "b.lt 10b",                   // мусор — молча игнорируем
            "cmp x10, #5",
            "b.gt 10b",
            "cmp x10, #1",
            "b.eq 11f",                   // do_open
            "cmp x10, #2",
            "b.eq 13f",                   // do_read
            "cmp x10, #3",
            "b.eq 15f",                   // do_write
            "cmp x10, #4",
            "b.eq 16f",                   // do_stat
            "b 18f",                      // do_close (op = 5)
            "11:",                        // do_open:
            "cmp x11, #3",
            "b.gt 20f",                   // bad_fd
            "b.eq 12f",                   // open_scr
            "mov x15, xzr",               // файлы 0..2: size 0
            "mov x16, xzr",
            "b 22f",                      // reply
            "12:",                        // open_scr:
            "ldr x15, [x20]",
            "mov x16, xzr",
            "b 22f",                      // reply
            "13:",                        // do_read:
            "cmp x11, #3",
            "b.gt 20f",                   // bad_fd
            "b.eq 14f",                   // read_scr
            "mov x15, xzr",               // пустой RO-файл: 0 байт, OK
            "mov x16, xzr",
            "b 22f",                      // reply
            "14:",                        // read_scr:
            "ldr x15, [x20]",             // scratch_len
            "add x16, x13, x14",          // offset+len
            "cmp x16, x15",
            "b.gt 19f",                   // err_einval
            "add x5, x20, #8",
            "add x5, x5, x13",            // src = data+8+offset
            "mov x6, x21",                // dst = общая страница
            "mov x7, x14",
            "1:",
            "cbz x7, 1f",
            "ldrb w8, [x5], #1",
            "strb w8, [x6], #1",
            "sub x7, x7, #1",
            "b 1b",
            "1:",
            "mov x15, x14",
            "mov x16, xzr",
            "b 22f",                      // reply
            "15:",                        // do_write:
            "cmp x11, #3",
            "b.gt 20f",                   // bad_fd
            "b.lt 21f",                   // err_eacces (0..2 — read-only)
            "movz x16, #4088",            // вместимость scratch: 4096-8
            "add x17, x13, x14",
            "cmp x17, x16",
            "b.gt 19f",                   // err_einval
            "mov x5, x21",                // src = общая страница
            "add x6, x20, #8",
            "add x6, x6, x13",            // dst = data+8+offset
            "mov x7, x14",
            "2:",
            "cbz x7, 2f",
            "ldrb w8, [x5], #1",
            "strb w8, [x6], #1",
            "sub x7, x7, #1",
            "b 2b",
            "2:",
            "add x16, x13, x14",          // scratch_len = max(old, offset+len)
            "ldr x17, [x20]",
            "cmp x16, x17",
            "b.ls 3f",
            "str x16, [x20]",
            "3:",
            "mov x15, x14",
            "mov x16, xzr",
            "b 22f",                      // reply
            "16:",                        // do_stat:
            "cmp x11, #3",
            "b.gt 20f",                   // bad_fd
            "b.eq 17f",                   // stat_scr
            "mov x15, xzr",
            "mov x16, xzr",
            "b 22f",                      // reply
            "17:",                        // stat_scr:
            "ldr x15, [x20]",
            "mov x16, xzr",
            "b 22f",                      // reply
            "18:",                        // do_close:
            "mov x15, xzr",               // v1: метка, всегда OK
            "mov x16, xzr",
            "b 22f",                      // reply
            "19:",                        // err_einval:
            "mov x15, xzr",
            "mov x16, #1",
            "b 22f",                      // reply
            "20:",                        // bad_fd:
            "mov x15, xzr",
            "mov x16, #2",
            "b 22f",                      // reply
            "21:",                        // err_eacces:
            "mov x15, xzr",
            "mov x16, #3",
            "b 22f",                      // reply
            "22:",                        // reply:
            "lsl x1, x16, #56",           // статус в 63:56
            "orr x1, x1, x15",            // value в 55:0
            "mov x0, x22",                // dst = EP_CONSOLE
            "mov x2, x23",                // токен SEND
            "svc #3",
            "b 10b",                      // loop
            options(noreturn)
        );
    }
}