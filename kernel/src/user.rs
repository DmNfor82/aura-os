/* ============================================================
src/user.rs — user-space процессы: U (EL0), console (EL0),
супервизор (EL0), контрольная задача M, драйвер virq (шаг 22),
драйвер vrtc — PL031 RTC (шаг 26),
производитель ta и потребитель tb (шаг 27).
Шаг 21: блобы заменены на ELF-образы из user-elf/.
Шаг 23a: единый запуск через опись Prog + spawn_prog().
Копирование PT_LOAD — через elf::copy_load_segment.
============================================================ */
use crate::println;
use crate::config::current_task_id;
use crate::arch::aarch64::mmu::USER_BASE;

pub const USER_CODE_VA: usize = USER_BASE;
pub const USER_STACK_VA: usize = USER_BASE + 0x10000;
pub const USER_STACK_TOP_VA: usize = USER_STACK_VA + 0x1000;

pub const CONSOLE_CODE_VA: usize      = USER_BASE + 0x20000;
pub const CONSOLE_STACK_VA: usize     = USER_BASE + 0x30000;
pub const CONSOLE_STACK_TOP_VA: usize = CONSOLE_STACK_VA + 0x1000;
pub const CONSOLE_UART_VA: usize      = USER_BASE + 0x40000;

pub const M_CODE_VA: usize      = USER_BASE + 0x60000;
pub const M_STACK_VA: usize     = USER_BASE + 0x70000;
pub const M_STACK_TOP_VA: usize = M_STACK_VA + 0x1000;

pub const SUP_CODE_VA: usize      = USER_BASE + 0x80000;
pub const SUP_STACK_VA: usize     = USER_BASE + 0x90000;
pub const SUP_STACK_TOP_VA: usize = SUP_STACK_VA + 0x1000;

pub const VIRQ_CODE_VA: usize      = USER_BASE + 0xA0000;
pub const VIRQ_STACK_VA: usize     = USER_BASE + 0xB0000;
pub const VIRQ_STACK_TOP_VA: usize = VIRQ_STACK_VA + 0x1000;

// Шаг 26: второй драйвер — PL031 RTC (vrtc).
pub const VRTC_CODE_VA: usize      = USER_BASE + 0xC0000;
pub const VRTC_STACK_VA: usize     = USER_BASE + 0xD0000;
pub const VRTC_STACK_TOP_VA: usize = VRTC_STACK_VA + 0x1000;

// Шаг 27: A и B переехали в user-space.
pub const TA_CODE_VA: usize      = USER_BASE + 0xE0000;
pub const TA_STACK_VA: usize     = USER_BASE + 0xF0000;
pub const TA_STACK_TOP_VA: usize = TA_STACK_VA + 0x1000;
pub const TB_CODE_VA: usize      = USER_BASE + 0x100000;
pub const TB_STACK_VA: usize     = USER_BASE + 0x110000;
pub const TB_STACK_TOP_VA: usize = TB_STACK_VA + 0x1000;

// Шаг 28: ramfs — первый файловый сервис (user-space).
pub const RAMFS_CODE_VA: usize      = USER_BASE + 0x120000;
pub const RAMFS_STACK_VA: usize     = USER_BASE + 0x130000;
pub const RAMFS_STACK_TOP_VA: usize = RAMFS_STACK_VA + 0x1000;
// data-фрейм ramfs: таблица файлов + содержимое (ELF его не грузит —
// .bss у user.ld NOLOAD, ядро нуление не гарантирует; состояние сервиса
// живёт здесь и инициализируется самим ramfs при старте).
pub const RAMFS_DATA_VA: usize      = USER_BASE + 0x150000;
// Разделяемая страница: у клиента — 0x50000, у ramfs — окно 0x160000.
// v1 — один клиент; массив окон по слотам — v2.
pub const SHARED_CLIENT_VA: usize   = USER_BASE + 0x50000;
pub const SHARED_RAMFS_VA: usize    = USER_BASE + 0x160000;

// Встроенные образы — fallback, если initrd не пришёл.
static BUILTIN_U:       &[u8]   = include_bytes!("../../user-programs/user-elf/u");
static BUILTIN_CONSOLE: &[u8]   = include_bytes!("../../user-programs/user-elf/console");
static BUILTIN_SUP:     &[u8]   = include_bytes!("../../user-programs/user-elf/sup");
static BUILTIN_M:       &[u8]   = include_bytes!("../../user-programs/user-elf/m");
static BUILTIN_VIRQ:    &[u8]   = include_bytes!("../../user-programs/user-elf/virq");
static BUILTIN_VRTC:    &[u8]   = include_bytes!("../../user-programs/user-elf/vrtc");
static BUILTIN_TA:      &[u8]   = include_bytes!("../../user-programs/user-elf/ta");
static BUILTIN_TB:      &[u8]   = include_bytes!("../../user-programs/user-elf/tb");
static BUILTIN_RAMFS: &[u8]     =   include_bytes!("../../user-programs/user-elf/ramfs");
static BUILTIN_INTRUDER: &[u8]  = include_bytes!("../../user-programs/user-elf/intruder");

// Регрессия: ожидаемые размеры PT_LOAD (программа + brk линкера).
const EXPECTED_U_TEXT: usize       = 104;   // 25 × 4 + brk
const EXPECTED_CONSOLE_TEXT: usize = 460;   // шаг 29: 114 × 4 + brk — сверить по objdump
const EXPECTED_SUP_TEXT: usize     = 28;    // 6 × 4 + brk
const EXPECTED_M_TEXT: usize       = 24;    // 5 × 4 + brk
const EXPECTED_VIRQ_TEXT: usize   = 120;    // 30 × 4 (остаток 22: яд-блок +4 инстр. после 22c-пролога; 29 × 4 + brk)
const EXPECTED_VRTC_TEXT: usize   = 144;    // шаг 26: 35 × 4 + brk — СВЕРИТЬ ПО OBJDUMP до сборки ядра!
const EXPECTED_TA_TEXT: usize      = 68;    // шаг 27: 16 × 4 + brk — СВЕРИТЬ ПО OBJDUMP до сборки ядра!
const EXPECTED_TB_TEXT: usize      = 48;    // шаг 27: 11 × 4 + brk — СВЕРИТЬ ПО OBJDUMP до сборки ядра!
const EXPECTED_RAMFS_TEXT: usize   = 436;   //шаг 28: 108 × 4 + brk — сверено по objdump
const EXPECTED_INTRUDER_TEXT: usize = 128;   // шаг 30: 31 × 4 + brk — сверено по objdump

// Канареечные слова: ловят устаревший/испорченный бинарь.
// sup word 2 — исправленный cbnz «сам на себя» (b5000002);
// u word 24 — дальний цикл; console word 19 — цикл recv;
// m word 3 — strb → Data Abort.
const CANARY_SUP:      (usize, u32) = (2,  0xB5000002);
const CANARY_U:        (usize, u32) = (24, 0x17FFFFE8);
const CANARY_CONSOLE: (usize, u32) = (100, 0x17FFFFFD); // b 42b: слово 100 → слово 97
const CANARY_M:        (usize, u32) = (3,  0x39000060);
const CANARY_VIRQ:     (usize, u32) = (28, 0x17FFFFEF);     // b 1b — офсет пересчитан по факту (−17 слов: путь через вставку)
const CANARY_VRTC:     (usize, u32) = (34, 0x17FFFFF6);     // шаг 26: b 1b — слово 34 → слово 24 (−10 слов), сверить по objdump!
const CANARY_TA: (usize, u32) = (15, 0x17FFFFF3);           // b → слово 2 (после инициализации x19/x20); сверено по objdump
const CANARY_TB: (usize, u32) = (10, 0x17FFFFF7);           // b → слово 1 (после инициализации x20); сверено по objdump
const CANARY_RAMFS: (usize, u32) = (107, 0x17FFFF9C);       // b 10b (главный цикл): слово 107 → слово 7; сверено по objdump
const CANARY_INTRUDER: (usize, u32) = (23, 0x17FFFFFF); // b 10b: слово 23 → слово 22; сверено по objdump

/* Шаг 23a: опись программы — всё, что нужно для запуска из initrd
(fallback — builtin). Добавление новой программы в систему =
новая запись Prog + один вызов spawn_prog() в main.rs. */
pub struct Prog {
    pub name:    &'static [u8],   // запись в initrd
    pub label:   &'static str,    // для печатей и load_elf
    builtin: &'static [u8],
    pub code_va:  usize,
    pub stack_va: usize,
    expected: usize,              // регрессия PT_LOAD
    canary:   (usize, u32),
    pub shared_client: bool,  // шаг 28: ядро выдаёт CAP_PAGE (слот 3) и мапит общую страницу
    pub is_ramfs: bool,       // шаг 28: data-фрейм + приёмник общих страниц клиентов
}

pub static PROG_INTRUDER: Prog = Prog { 
    name: b"intruder", 
    label: "intruder",
    builtin: BUILTIN_INTRUDER, 
    code_va: USER_BASE + 0x180000, 
    stack_va: USER_BASE + 0x190000,
    expected: EXPECTED_INTRUDER_TEXT, 
    canary: CANARY_INTRUDER, 
    shared_client: false, 
    is_ramfs: false 
};

pub static PROG_U:       Prog = Prog { name: b"u",       label: "u",
    builtin: BUILTIN_U,       code_va: USER_CODE_VA,      stack_va: USER_STACK_VA,
    expected: EXPECTED_U_TEXT,       canary: CANARY_U, shared_client: false, is_ramfs: false };

pub static PROG_CONSOLE: Prog = Prog { name: b"console", label: "console",
    builtin: BUILTIN_CONSOLE, code_va: CONSOLE_CODE_VA,   stack_va: CONSOLE_STACK_VA,
    expected: EXPECTED_CONSOLE_TEXT, canary: CANARY_CONSOLE, shared_client: true, is_ramfs: false };

pub static PROG_SUP:     Prog = Prog { name: b"sup",     label: "sup",
    builtin: BUILTIN_SUP,     code_va: SUP_CODE_VA,       stack_va: SUP_STACK_VA,
    expected: EXPECTED_SUP_TEXT,     canary: CANARY_SUP, shared_client: false, is_ramfs: false };

pub static PROG_M:       Prog = Prog { name: b"m",       label: "m",
    builtin: BUILTIN_M,       code_va: M_CODE_VA,         stack_va: M_STACK_VA,
    expected: EXPECTED_M_TEXT,       canary: CANARY_M, shared_client: false, is_ramfs: false };

pub static PROG_VIRQ: Prog = Prog { name: b"virq", label: "virq",
    builtin: BUILTIN_VIRQ,    code_va: VIRQ_CODE_VA,      stack_va: VIRQ_STACK_VA,
    expected: EXPECTED_VIRQ_TEXT,    canary: CANARY_VIRQ, shared_client: false, is_ramfs: false };

pub static PROG_VRTC: Prog = Prog { name: b"vrtc", label: "vrtc",
    builtin: BUILTIN_VRTC,    code_va: VRTC_CODE_VA,      stack_va: VRTC_STACK_VA,
    expected: EXPECTED_VRTC_TEXT,    canary: CANARY_VRTC, shared_client: false, is_ramfs: false };
// Шаг 27: производитель и потребитель — в user-space.
pub static PROG_TA: Prog = Prog { name: b"ta", label: "ta",
    builtin: BUILTIN_TA,      code_va: TA_CODE_VA,        stack_va: TA_STACK_VA,
    expected: EXPECTED_TA_TEXT,      canary: CANARY_TA, shared_client: false, is_ramfs: false };
pub static PROG_TB: Prog = Prog { name: b"tb", label: "tb",
    builtin: BUILTIN_TB,      code_va: TB_CODE_VA,        stack_va: TB_STACK_VA,
    expected: EXPECTED_TB_TEXT,      canary: CANARY_TB, shared_client: false, is_ramfs: false };
pub static PROG_LIST: [&Prog; 10] = [&PROG_U, &PROG_CONSOLE, &PROG_M, &PROG_SUP,
    &PROG_VIRQ, &PROG_VRTC, &PROG_TA, &PROG_TB, &PROG_RAMFS, &PROG_INTRUDER];
pub static PROG_RAMFS: Prog = Prog { name: b"ramfs", label: "ramfs",
    builtin: BUILTIN_RAMFS,   code_va: RAMFS_CODE_VA,       stack_va: RAMFS_STACK_VA,
    expected: EXPECTED_RAMFS_TEXT,   canary: CANARY_RAMFS,
    shared_client: false, is_ramfs: true };


static mut BLOB_FRAMES: [(usize, usize, usize); 12] = [(0, 0, 0); 12]; // (code, stack, data)

/// Шаг 28: id ramfs-задачи (usize::MAX — сервис не спавнен).
/// Запись — только из spawn_prog (is_ramfs), чтение — клиенты при выдаче
/// общей страницы. Доступ через addr_of_mut/addr_of — без &mut на static.
pub static mut RAMFS_TASK: usize = usize::MAX;

/// Выбор источника блоба: initrd, если образ найден, иначе встроенное.
/// Возвращает срез и метку источника для диагностики.
fn pick(name: &[u8], builtin: &'static [u8]) -> (&'static [u8], &'static str) {
    match crate::initrd::get() {
        Some(img) => match crate::initrd::blob_slice(&img, name) {
            Some(b) => (b, "initrd"),
            None    => (builtin, "builtin"),
        },
        None => (builtin, "builtin"),
    }
}
  
pub fn register_task_frames(task: usize, code: usize, stack: usize, data: usize) {
    unsafe { BLOB_FRAMES[task] = (code, stack, data); }
}

fn take_frames(task: usize) -> (usize, usize, usize) {
    unsafe {
        let v = BLOB_FRAMES[task];
        BLOB_FRAMES[task] = (0, 0, 0);
        v
    }
}

/// Шаг 21: загрузка ELF-образа в фрейм: разбор заголовков,
/// копирование PT_LOAD, регрессия размера, канарейка.
fn load_elf(image: &[u8], what: &str, frame: usize,
        expected: usize, canary: (usize, u32)) {
    crate::elf::check(image, what);
    let filesz = crate::elf::copy_load_segment(image, what, frame);
    assert_eq!(filesz, expected,
        "{}: размер сегмента {} != ожидаемого {}", what, filesz, expected);
    let w = unsafe { ((frame as *const u32).add(canary.0)).read_volatile() };
    assert_eq!(w, canary.1,
        "{}: слово {} = {:#x}, ожидалось {:#x} — образ устарел?",
        what, canary.0, w, canary.1);
}

/// Шаг 23a: единый запуск программы из initrd (fallback — builtin):
/// кадры → загрузка ELF → spawn на CPU → таблицы → привязка.
pub fn spawn_prog(p: &Prog, cpu: usize) -> usize {
    println!("[USER] запуск {}: code VA={:#x} cpu={}", p.label, p.code_va, cpu);
    assert!(p.code_va % 4096 == 0, "VA не выровнен: {}", p.label);

    let code  = crate::pmm::alloc_frame().expect("no frame for code");
    let stack = crate::pmm::alloc_frame().expect("no frame for stack");

    let (bytes, from) = pick(p.name, p.builtin);
    crate::println!("[ELF] {}: source={} ptr=0x{:x} len={}",
        p.label, from, bytes.as_ptr() as usize, bytes.len());
    load_elf(bytes, p.label, code, p.expected, p.canary);

    let task = crate::sched::spawn_user_on(cpu as u8, p.code_va, (p.stack_va + 0x1000) as u64);
    let pt = crate::arch::aarch64::mmu::init_task_tables(task);
    crate::arch::aarch64::mmu::user_map_task(pt, p.code_va,  code,  true,  false);
    crate::arch::aarch64::mmu::user_map_task(pt, p.stack_va, stack, false, true);

    // Шаг 28: ramfs — data-фрейм под таблицу файлов и содержимое.
    let mut data_pa = 0usize;
    if p.is_ramfs {
        data_pa = crate::pmm::alloc_frame().expect("no frame for ramfs data");
        crate::arch::aarch64::mmu::user_map_task(pt, RAMFS_DATA_VA, data_pa, false, true);
    }
    register_task_frames(task, code, stack, data_pa);
    crate::sched::set_pt(task, pt.0, pt.1, pt.2);
    println!("[USER] {}: таблицы привязаны (task {})", p.label, task);

    if p.is_ramfs {
        unsafe { core::ptr::addr_of_mut!(RAMFS_TASK).write_volatile(task); }
        println!("[RAMFS] сервис зарегистрирован (task {}), data VA={:#x}", task, RAMFS_DATA_VA);
    }

    // Шаг 28: клиент ramfs — CAP_PAGE (слот 3) + общая страница в оба AS.
    // Порядок гарантирует манифест (ramfs раньше console); при старом
    // образе (fallback) ramfs нет — клиент живёт без файлового сервиса.
    if p.shared_client {
        let ramfs = unsafe { core::ptr::addr_of!(RAMFS_TASK).read_volatile() };
        if ramfs == usize::MAX {
            println!("[RAMFS] клиент {} без сервиса (ramfs не спавнен)", p.label);
        } else {
            let pa = crate::pmm::alloc_frame().expect("no frame for shared page");
            crate::caps::grant_resource(task, 3, crate::caps::CAP_PAGE,
                crate::caps::RIGHT_READ | crate::caps::RIGHT_WRITE,
                pa as u64, crate::config::FRAME_SIZE as u64);
            let rpt = crate::sched::pt_of(ramfs);
            crate::arch::aarch64::mmu::user_map_task(pt,   SHARED_CLIENT_VA, pa, false, true);
            crate::arch::aarch64::mmu::user_map_task(rpt,  SHARED_RAMFS_VA,  pa, false, true);
            println!("[RAMFS] общая страница pa={:#x}: клиент VA={:#x}, ramfs VA={:#x}",
                     pa, SHARED_CLIENT_VA, SHARED_RAMFS_VA);
        }
    }
    task
}


/// Поиск описи по имени (для манифеста).
pub fn prog_by_name(name: &[u8]) -> Option<&'static Prog> {
    PROG_LIST.iter().copied().find(|p| p.name == name)
}

/// Запуск по имени из манифеста. None — имени нет в описи ядра.
pub fn spawn_prog_by_name(name: &[u8], cpu: usize) -> Option<usize> {
    prog_by_name(name).map(|p| spawn_prog(p, cpu))
}

/// D1: полная пересборка супервизора в СУЩЕСТВУЮЩЕМ слоте.
/// Вызывается из kill_current, когда старые фреймы и таблицы уже
/// освобождены и контекст переключён.
pub fn rebuild_sup(slot: usize) {
    rebuild_prog(slot, &PROG_SUP);
    // Капы персистентны по id, revoke не было — перегрант для консистентности.
    crate::caps::grant(slot, 0, crate::caps::CAP_RECV, crate::caps::RIGHT_EXEC);
    crate::caps::grant(slot, 1, crate::caps::CAP_SUP,  crate::caps::RIGHT_EXEC);
    crate::println!("[SUP] recovery: блоб и таблицы пересобраны (slot {})", slot);
}

/// Фаза C: восстановление user-программы в СУЩЕСТВУЮЩЕМ слоте.
/// Зеркало spawn_prog без спавна нового слота: кадры → ELF (с канарейкой
/// и регрессией размера) → таблицы → привязка. Вызывается рестарт-путём
/// супервизора ПОСЛЕ respawn_user_on_slot.
pub fn rebuild_prog(slot: usize, p: &Prog) {
    let code = crate::pmm::alloc_frame().expect("rebuild: no code frame");
    let stack = crate::pmm::alloc_frame().expect("rebuild: no stack frame");
    let (bytes, from) = pick(p.name, p.builtin);
    crate::println!("[ELF] {}-rebuild: source={} ptr=0x{:x} len={}",
        p.label, from, bytes.as_ptr() as usize, bytes.len());
    load_elf(bytes, p.label, code, p.expected, p.canary);
    let pt = crate::arch::aarch64::mmu::init_task_tables(slot);
    crate::arch::aarch64::mmu::user_map_task(pt, p.code_va,  code,  true,  false);
    crate::arch::aarch64::mmu::user_map_task(pt, p.stack_va, stack, false, true);
    register_task_frames(slot, code, stack, 0);
    crate::sched::set_pt(slot, pt.0, pt.1, pt.2);
    crate::println!("[USER] {} восстановлен (slot {})", p.label, slot);
}

/// Фаза C: пере-грант virq после рестарта. Единый источник истины —
/// таблица грантов (initrd → builtin): применяются ТЕ ЖЕ записи и ТА ЖЕ
/// grant_apply, что при загрузке системы. Смена IntID/слотов в манифесте
/// автоматически согласована с рестартом — дубликата констант нет.
/// grant_apply для MAN_KIND_IRQ сам зовёт register_owner — владелец
/// линии встаёт до первого recv рестартованного драйвера.
pub fn grants_virq(task: usize) {
    let grants = crate::initrd::get()
        .and_then(|img| crate::initrd::grants(&img))
        .unwrap_or(&crate::initrd::BUILTIN_GRANTS);
    for g in grants {
        if crate::initrd::grant_name(g) == b"virq".as_slice() {
            crate::initrd::grant_apply(g, task);
        }
    }
}

/// Шаг 26: пере-грант vrtc после рестарта — зеркало grants_virq.
/// В этом шаге рестарт vrtc не тестируется; функция на месте для
/// будущей проверки рестарт-пути второго драйвера.
pub fn grants_vrtc(task: usize) {
    let grants = crate::initrd::get()
        .and_then(|img| crate::initrd::grants(&img))
        .unwrap_or(&crate::initrd::BUILTIN_GRANTS);
    for g in grants {
        if crate::initrd::grant_name(g) == b"vrtc".as_slice() {
            crate::initrd::grant_apply(g, task);
        }
    }
}

/// Шаг 27: пере-грант ta после рестарта — зеркало grants_virq.
pub fn grants_ta(task: usize) {
    let grants = crate::initrd::get()
        .and_then(|img| crate::initrd::grants(&img))
        .unwrap_or(&crate::initrd::BUILTIN_GRANTS);
    for g in grants {
        if crate::initrd::grant_name(g) == b"ta".as_slice() {
            crate::initrd::grant_apply(g, task);
        }
    }
}

/// Шаг 27: пере-грант tb после рестарта — зеркало grants_virq.
pub fn grants_tb(task: usize) {
    let grants = crate::initrd::get()
        .and_then(|img| crate::initrd::grants(&img))
        .unwrap_or(&crate::initrd::BUILTIN_GRANTS);
    for g in grants {
        if crate::initrd::grant_name(g) == b"tb".as_slice() {
            crate::initrd::grant_apply(g, task);
        }
    }
}


/// Убить текущую задачу. Порядок критичен: сначала переключиться
/// (TTBR0 уйдёт с таблиц убитой задачи), потом освобождать память.
pub fn kill_current(frame: usize) -> usize {
    let cur = current_task_id();
    let new_frame = crate::sched::terminate_current(frame);
    let (code, stack, data) = take_frames(cur);
    for pa in [code, stack, data] {
        if pa != 0 && !crate::pmm::free_frame(pa) {
            println!("[USER] ошибка освобождения фрейма {:#x}", pa);
        }
    }
    let pt = crate::sched::take_pt(cur);
    crate::arch::aarch64::mmu::free_task_tables(pt);
    // Шаг 22: снять владение прерываниями — иначе рестарт драйвера
    // упрётся в compare_exchange с мёртвым владельцем в IRQ_OWNERS.
    // Идемпотентно для задач без IRQ: compare_exchange не найдёт совпадений.
    crate::arch::aarch64::irq::release_owner(cur);
    crate::println!("user: process {} killed, frames+tables released", cur);
    if cur == crate::supervisor::sup_slot() {
        crate::supervisor::recover_supervisor();   // D1: фиксированное правило ядра
    }
    new_frame
}

/// Шаг 19a: fault из EL0 у user-задачи. Диагностика в UART, затем kill.
/// Шаг 22 (фикс run113): событие ПОСЛЕ kill, не до. Прежний порядок
/// (report до kill — правило 20a) открывал гонку: супервизор успевал
/// respawn+rebuild+grants, пока kill-путь ещё работал на фолт-ЦПУ, и
/// затем take_pt/take_frames затирали СВЕЖЕЕ состояние слота (run113:
/// «svc#6 denied: has no tables» → второй фолт → halt). Теперь событие
/// ставится в очередь, когда слот полностью мёртв: таблицы освобождены,
/// фреймы отданы, владение IRQ снято. Слоту после kill ничего не нужно —
/// событие несёт только id, реестр регистрации персистентен.
/// Для самого супервизора D1-восстановление делает kill_current
/// (recover_supervisor) — само-событие не ставится, чтобы восстановленный
/// суп не рестартировал сам себя по stale-событию.
pub fn handle_user_fault(ec: u64, esr: u64, frame: usize) -> usize {
    let cur = current_task_id();
    let far: u64;
    unsafe { core::arch::asm!("mrs {}, far_el1", out(reg) far); }
    crate::println!("[USER FAULT] EC={:#04x} ESR={:#018x} FAR={:#018x}", ec, esr, far);
    if ec == 0x20 || ec == 0x24 {
        let dfsc = esr & 0x3F;
        let wnr = (esr >> 6) & 1;
        let why = match dfsc {
            0x04..=0x07 => "translation fault",
            0x08..=0x0B => "access flag fault",
            0x0C..=0x0F => "permission fault",
            0x21 => "alignment fault",
            _ => "other",
        };
        crate::println!("  cause: {} (DFSC={:#04x}), {}", why, dfsc,
            if wnr == 1 { "write" } else { "read" });
    }
    crate::println!("  task {}", cur);
    let new_frame = kill_current(frame);
    if cur != crate::supervisor::sup_slot() {
        crate::supervisor::report_fault(cur);
    }
    new_frame
}