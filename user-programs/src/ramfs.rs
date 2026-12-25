// ramfs.rs — файловый сервис (шаг 28). slot 0 = CAP_RECV, slot 1 = SEND→console.
// Протокол v1.2 (шаг 31): слово-запрос (x1 при svc#3 на EP_RAMFS):
//   63:56 opcode (1=OPEN,2=READ,3=WRITE,4=STAT,5=CLOSE,6=CREATE), 55:48 fd,
//   47:40 токен CAP_PAGE (проверен ядром до доставки), 39:24 offset, 23:8 len.
// Ответ (x1 при svc#3 на EP_CONSOLE): 63:56 статус
//   (0=OK,1=EINVAL,2=EBADF,3=EACCES,4=ENOSPC), 55:0 значение
//   (OPEN/STAT = размер, READ/WRITE = len, CREATE = новый fd).
// Данные — через общую страницу: у ramfs VA SHARED_RAMFS_VA.
// Состояние — data-фрейм RAMFS_DATA_VA (раскладка v1.2):
//   [0..8)      резерв (0)
//   [8..136)    fd-таблица: 8 записей × 16 байт
//               [0] state (0=свободен, 1=открыт), [1] mode (0=RO,1=RW),
//               [2] owner (токен CAP_PAGE; у fd 0..3 = 0), [3] резерв,
//               [4..8) store_off u32, [8..12) capacity u32, [12..16) size u32
//   [136..3072) хранилище scratch (fd 3), capacity 2936
//   [3072..4096) 4 слота создаваемых файлов × 256 байт (CREATE, fd 4..7)
// fd 0..3 — системные: всегда открыты, не закрываются (CLOSE → EINVAL).
// fd 4..7 — выдаются CREATE'ом; owner = токен запроса; READ/WRITE/STAT/CLOSE
//   на них сравнивают токен запроса с owner (не совпал → EACCES).
// Init: единственный писатель таблицы — ramfs; обнуляем fdt и строим
//   начальное состояние при старте, полагаться на .bss нельзя (user.ld NOLOAD).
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
            // --- init: резервный заголовок + обнуление fdt (128 байт) ---
            "str xzr, [x20]",
            "mov x9, x20",
            "add x9, x9, #8",
            "mov x10, #8",
            "1:",
            "str xzr, [x9], #8",
            "str xzr, [x9], #8",
            "sub x10, x10, #1",
            "cbnz x10, 1b",
            // --- init: fd 0..3 предоткрыты (state=1) ---
            "mov w11, #1",
            "strb w11, [x20, #8]",
            "strb w11, [x20, #24]",
            "strb w11, [x20, #40]",
            "strb w11, [x20, #56]",
            // --- init: fd 3 = scratch: mode=1, off=136, cap=2936, size=0 ---
            "strb w11, [x20, #57]",
            "mov w12, #136",
            "str w12, [x20, #60]",
            "mov w12, #2936",
            "str w12, [x20, #64]",
            "10:",                        // loop
            "mov x1, xzr",                // recv: токен slot 0
            "svc #4",                     // x0 = слово-запрос
            "lsr x10, x0, #56",           // op
            "ubfx x11, x0, #48, #8",      // fd
            "ubfx x12, x0, #40, #8",      // токен (владелец, v1.2)
            "ubfx x13, x0, #24, #16",     // offset
            "ubfx x14, x0, #8, #16",      // len
            "cmp x10, #1",
            "b.lt 10b",                   // мусор — молча игнорируем
            "cmp x10, #6",
            "b.gt 10b",
            "cmp x10, #1",
            "b.eq 11f",                   // do_open
            "cmp x10, #2",
            "b.eq 13f",                   // do_read
            "cmp x10, #3",
            "b.eq 15f",                   // do_write
            "cmp x10, #4",
            "b.eq 16f",                   // do_stat
            "cmp x10, #5",
            "b.eq 18f",                   // do_close
            "b 24f",                      // do_create (op = 6)
            "11:",                        // do_open: fd 0..3, ответ = size
            "cmp x11, #3",
            "b.gt 20f",
            "bl 99f",                     // x15 = addr записи
            "ldr w15, [x15, #12]",        // size
            "mov x16, xzr",
            "b 22f",
            "13:",                        // do_read:
            "cmp x11, #7",
            "b.gt 20f",
            "bl 99f",
            "ldrb w16, [x15]",            // state
            "cbz w16, 20f",               // EBADF
            "cmp x11, #3",
            "b.ls 131f",                  // fd 0..3 — без owner-проверки
            "ldrb w16, [x15, #2]",        // owner
            "cmp w16, w12",
            "b.ne 21f",                   // чужой токен → EACCES
            "131:",
            "ldr w16, [x15, #4]",         // store_off
            "ldr w15, [x15, #12]",        // size
            "add x17, x13, x14",
            "cmp x17, x15",
            "b.gt 19f",                   // EINVAL
            "add x5, x20, x16",
            "add x5, x5, x13",            // src = data + store_off + offset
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
            "b 22f",
            "15:",                        // do_write:
            "cmp x11, #7",
            "b.gt 20f",
            "bl 99f",
            "ldrb w16, [x15]",            // state
            "cbz w16, 20f",               // EBADF
            "ldrb w16, [x15, #1]",        // mode
            "cbz w16, 21f",               // RO → EACCES (покрывает fd 0..2)
            "cmp x11, #3",
            "b.ls 151f",                  // fd 3 — без owner-проверки
            "ldrb w16, [x15, #2]",
            "cmp w16, w12",
            "b.ne 21f",
            "151:",
            "ldr w16, [x15, #4]",         // store_off
            "ldr w17, [x15, #8]",         // capacity
            "ldr w18, [x15, #12]",        // size
            "add x9, x13, x14",
            "cmp x9, x17",
            "b.gt 19f",                   // EINVAL
            "mov x5, x21",                // src = общая страница
            "add x6, x20, x16",
            "add x6, x6, x13",            // dst = data + store_off + offset
            "mov x7, x14",
            "2:",
            "cbz x7, 2f",
            "ldrb w8, [x5], #1",
            "strb w8, [x6], #1",
            "sub x7, x7, #1",
            "b 2b",
            "2:",
            "add x9, x13, x14",           // size = max(size, offset+len)
            "cmp x9, x18",
            "b.ls 3f",
            "str w9, [x15, #12]",
            "3:",
            "mov x15, x14",
            "mov x16, xzr",
            "b 22f",
            "16:",                        // do_stat:
            "cmp x11, #7",
            "b.gt 20f",
            "bl 99f",
            "ldrb w16, [x15]",
            "cbz w16, 20f",
            "cmp x11, #3",
            "b.ls 161f",
            "ldrb w16, [x15, #2]",
            "cmp w16, w12",
            "b.ne 21f",
            "161:",
            "ldr w15, [x15, #12]",        // size
            "mov x16, xzr",
            "b 22f",
            "18:",                        // do_close:
            "cmp x11, #7",
            "b.gt 20f",
            "cmp x11, #3",
            "b.ls 19f",                   // системные не закрываются → EINVAL
            "bl 99f",
            "ldrb w16, [x15]",
            "cbz w16, 20f",               // уже закрыт → EBADF
            "ldrb w16, [x15, #2]",
            "cmp w16, w12",
            "b.ne 21f",
            "strb wzr, [x15]",            // state=0; слот и хранилище освобождены
            "mov x15, xzr",
            "mov x16, xzr",
            "b 22f",
            "24:",                        // do_create: первый свободный из fd 4..7
            "mov x9, #4",
            "25:",
            "lsl x15, x9, #4",
            "add x15, x15, x20",
            "add x15, x15, #8",
            "ldrb w16, [x15]",
            "cbz w16, 26f",               // свободен → нашли
            "add x9, x9, #1",
            "cmp x9, #8",
            "b.lt 25b",
            "mov x15, xzr",               // нет свободных → ENOSPC
            "mov x16, #4",
            "b 22f",
            "26:",
            "mov w17, #1",
            "strb w17, [x15]",            // state=1
            "strb w17, [x15, #1]",        // mode=1 (RW)
            "strb w12, [x15, #2]",        // owner = токен запроса
            "sub x16, x9, #4",
            "lsl x16, x16, #8",           // 256 × (fd − 4)
            "add x16, x16, #3072",
            "str w16, [x15, #4]",         // store_off
            "mov w16, #256",
            "str w16, [x15, #8]",         // capacity
            "str wzr, [x15, #12]",        // size = 0
            "mov x15, x9",                // ответ = fd
            "mov x16, xzr",
            "b 22f",
            "19:",                        // err_einval:
            "mov x15, xzr",
            "mov x16, #1",
            "b 22f",
            "20:",                        // bad_fd:
            "mov x15, xzr",
            "mov x16, #2",
            "b 22f",
            "21:",                        // err_eacces:
            "mov x15, xzr",
            "mov x16, #3",
            "b 22f",
            "22:",                        // reply:
            "lsl x1, x16, #56",           // статус в 63:56
            "orr x1, x1, x15",            // value в 55:0
            "mov x0, x22",                // dst = EP_CONSOLE
            "mov x2, x23",                // токен SEND
            "svc #3",
            "b 10b",
            "99:",                        // addr_of: x15 = data + 8 + 16×fd
            "lsl x15, x11, #4",
            "add x15, x15, x20",
            "add x15, x15, #8",
            "ret",
            options(noreturn)
        );
    }
}