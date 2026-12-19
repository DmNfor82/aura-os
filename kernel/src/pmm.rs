/* ============================================================
   src/pmm.rs — шаг 9: физический менеджер памяти (PMM).

   ЗАЧЕМ ЭТОТ ФАЙЛ: MMU дал нам трансляцию, но переводить
   пока нечего — адресным пространствам, стекам ядра, будущим
   процессам нужны физические фреймы. PMM — единственный владелец
   физической памяти ядра: он знает, какой фрейм свободен, какой
   занят, и не выдаёт один и тот же дважды.

   СХЕМА: битовая карта. 1 бит = 1 фрейм.
     бит = 0 → фрейм свободен;
     бит = 1 → фрейм занят.
   Карта живёт в .bss: её обнуляет _start, поэтому ДО init() все
   фреймы числятся свободными — это неверно, и init() обязан
   пометить занятые ядром до первого alloc.

   ПОРТАТИВНОСТЬ: здесь нет ни одного адреса конкретной платы.
   С шага 14 границы RAM приходят в init_from() из DTB; config
   задаёт КАРКАС: максимальный размер карты и ожидаемую базу.
   Логика раздачи — чистая переносимая часть, как sched/ipc:
   при порте на новую плату этот файл не трогается.

   ДИСЦИПЛИНА ВЛАДЕНИЯ (инвариант 10): фрейм либо свободен, либо
   занят кем-то одним. Двойное освобождение — нарушение владения:
   PMM обнаруживает его и валит систему с диагностикой, а не молча
   портит карту. Сначала discipline, потом capability — фундамент.
   ============================================================ */

/* Каркас и гранула — из config. RAM_BASE/RAM_SIZE теперь НЕ истина,
   а рамка: init_from() сверяет с ней то, что сказало дерево.
   Дублировать их литералами здесь запрещено инвариантом 9-бис. */
use crate::config::{RAM_BASE, RAM_SIZE, FRAME_SIZE};

/* Максимальное число фреймов, под которое скомпилирована карта.
    Фактическое число фреймов устанавливает init_from() из DTB. */
const FRAMES_MAX: usize = RAM_SIZE / FRAME_SIZE;

/* Число 64-битных слов в битовой карте: по максимуму каркаса.
    Для 128 МБ и фрейма 4 КБ — 512 слов = 4 КБ, ровно один фрейм.
    Симметрия сохранена: при -m 64M верхняя половина карты
    просто не используется. */
const BITMAP_WORDS: usize = FRAMES_MAX / 64;

/* Компиляционные ассерты PMM: абсурдная конфигурация падает при
    сборке, а не в QEMU. */
const _: () = assert!(
    FRAMES_MAX % 64 == 0,
    "RAM size must be a whole number of u64 bitmap words"
);

/* --- Битовая карта фреймов ---
    Глобальное состояние PMM. Живёт в .bss (обнулена _start).
    Приватная: наружу выпускаются только функции ниже — сырые
    указатели на карту не покидают модуль, инварианты карты
    поддерживаются только ею самой. */
static mut BITMAP: [u64; BITMAP_WORDS] = [0; BITMAP_WORDS];

/* Фактические границы и число фреймов — устанавливаются init_from().
    До init_from() значения валидны, но равны каркасу config:
    graceful-путь при отказе дерева. */
static mut RAM_BASE_RT: usize = RAM_BASE;
static mut FRAMES_RT: usize = FRAMES_MAX;

/* Счётчик свободных фреймов. Диагностический. До init_from()
    держит каркасное значение; init_from() сводит его к реальности. */
static mut FREE_COUNT: usize = FRAMES_MAX;

// Определение PMM_LOCK
static PMM_LOCK: crate::lock::SpinLock = crate::lock::SpinLock::new();
   
#[inline]
pub fn pmm_lock() -> u64 {
    PMM_LOCK.lock()
}
   
#[inline]
pub fn pmm_unlock(daif: u64) {
    PMM_LOCK.unlock(daif)
}
/* Границы RAM текущего прогона — фактические, не каркасные. */
fn ram_base() -> usize { unsafe { core::ptr::addr_of!(RAM_BASE_RT).read_volatile() } }
fn frames_total() -> usize { unsafe { core::ptr::addr_of!(FRAMES_RT).read_volatile() } }

/* Вычислить физический адрес фрейма по его номеру в карте.
    Номер 0 соответствует базе RAM из дерева (а не физическому нулю!). */
fn frame_pa(idx: usize) -> usize {
    ram_base() + idx * FRAME_SIZE
}

/* Обратное преобразование: физический адрес → номер в карте.
    Возвращает None для адреса вне фактических границ RAM —
    защита от free() чужим адресом (например, из MMIO-окна):
    чужой адрес не трогаем, сообщаем отказом, не паникой. */
fn frame_idx(pa: usize) -> Option<usize> {
    let base = ram_base();
    let total = frames_total() * FRAME_SIZE;
    if pa < base || pa >= base + total {
        return None;
    }
    Some((pa - base) / FRAME_SIZE)
}

/* Остановка ядра с замаскированными прерываниями.
    Используется при фатальных нарушениях владения (двойной free). */
fn halt() -> ! {
    unsafe { core::arch::asm!("msr daifset, #2"); } /* маскируем IRQ */
    loop { core::hint::spin_loop(); }
}
   
/* ============================================================
    pub fn init_from(ram_base, ram_size, kernel_end_pa) — шаг 14в.

    Границы RAM даёт Device Tree (через dtb::ram_base/ram_size);
    kernel_end_pa — первый физический адрес ПОСЛЕ образа ядра.

    Сверка с каркасом config: база обязана совпасть (на virt так
    и есть), размер — не превышать каркас (карта скомпилирована
    под него). Нарушение — отказ с диагностикой и работа на
    каркасе, не тихое переполнение карты: graceful по образцу
    пути denial.
    ============================================================ */
pub fn init_from(ram_base_dt: u64, ram_size_dt: u64, kernel_end_pa: usize) {
    unsafe {
        /* Сверка базы: дерево говорит то же место, что каркас? */
        if ram_base_dt as usize != RAM_BASE {
            crate::println!(
                "pmm: DTB base 0x{:x} != config 0x{:x} — работаем на каркасе",
                ram_base_dt, RAM_BASE
            );
            return;
        }
        /* Сверка размера: фактический не больше скомпилированной карты. */
        if ram_size_dt as usize > RAM_SIZE {
            crate::println!(
                "pmm: DTB size 0x{:x} > config 0x{:x} — работаем на каркасе",
                ram_size_dt, RAM_SIZE
            );
            return;
        }

        /* Принять границы дерева. */
        core::ptr::addr_of_mut!(RAM_BASE_RT).write_volatile(ram_base_dt as usize);
        let frames = (ram_size_dt / FRAME_SIZE as u64) as usize;
        core::ptr::addr_of_mut!(FRAMES_RT).write_volatile(frames);

        /* Число занятых фреймов: граница округляется ВВЕРХ до
            фрейма — хвост образа ядра резервируем целиком. */
        let used_end = (kernel_end_pa - ram_base_dt as usize + FRAME_SIZE - 1)
            / FRAME_SIZE;

        /* Пометить занятыми все фреймы [0, used_end). */
        for i in 0..used_end {
            let w = i / 64;
            let b = i % 64;
            BITMAP[w] |= 1 << b;
        }

        /* Парность: счётчик сводится к реальности карты. */
        FREE_COUNT = frames - used_end;

        let free = FREE_COUNT;
        crate::println!(
            "pmm: RAM base=0x{:x} size=0x{:x} frames={} ({} reserved, {} free)",
            ram_base_dt, ram_size_dt, frames, used_end, free
        );
    }
}

/* Старый вход (шаг 9) — обёртка над init_from с каркасными границами.
    Оставлен, чтобы ничего, кроме kernel_main, не сломалось. */
pub fn init(kernel_end_pa: usize) {
    let daif = pmm_lock();
    init_from(RAM_BASE as u64, RAM_SIZE as u64, kernel_end_pa);
    pmm_unlock(daif);
}

/* ============================================================
    pub fn alloc_frame() — выдать один свободный фрейм.
    Возврат: физический адрес фрейма или None, если память кончилась.
    Поиск только по ФАКТИЧЕСКОМУ числу фреймов — верхний хвост карты
    за пределами дерева не раздаётся.
    ============================================================ */
pub fn alloc_frame() -> Option<usize> {
    let daif = pmm_lock();
    
    let total = frames_total();
    let result = unsafe {
        let words = (total + 63) / 64;
        
        for w in 0..words {
            if BITMAP[w] == !0u64 {
                continue; // Слово полностью занято
            }
            
            let b = BITMAP[w].trailing_ones() as usize;
            
            // Проверка выхода за границы
            if w * 64 + b >= total {
                crate::println!("[PMM] Достигнута граница фреймов");
                break;
            }
            
            // Помечаем фрейм как занятый
            BITMAP[w] |= 1 << b;
            FREE_COUNT -= 1;
            
            pmm_unlock(daif);
            return Some(frame_pa(w * 64 + b));
        }
        
        crate::println!("[PMM] Нет свободных фреймов");
        None
    };
    
    pmm_unlock(daif);
    result
}

/* ============================================================
    pub fn free_frame(pa) — вернуть фрейм системе.
    Шаг 13d: замок на весь путь — проверка двойного free и
    снятие бита обязаны быть атомарны как единое целое.
    ============================================================ */
pub fn free_frame(pa: usize) -> bool {
    let daif = pmm_lock();
    let r = unsafe { free_frame_locked(pa) };
    pmm_unlock(daif);
    r
}

/* Тело без замка: вызывается только из free_frame, который держит замок. */
unsafe fn free_frame_locked(pa: usize) -> bool {
    /* Чужой адрес: вне фактической RAM — ничего не делаем, отказ. */
    let Some(idx) = frame_idx(pa) else {
        crate::println!("pmm: free of out-of-RAM pa {:#x}", pa);
        return false;
    };

    /* Невыровненный адрес: не может быть фреймом. */
    if pa % FRAME_SIZE != 0 {
        crate::println!("pmm: free of unaligned pa {:#x}", pa);
        return false;
    }

    /* Фрейм за фактической границей дерева: карта мертва там,
        где каркас шире дерева — выдача его невозможна, free — тоже. */
    if idx >= frames_total() {
        crate::println!("pmm: free of out-of-range pa {:#x}", pa);
        return false;
    }

    let w = idx / 64;
    let b = idx % 64;

    /* Бит уже снят → двойной free. Halt под замком. */
    if BITMAP[w] & (1 << b) == 0 {
        crate::println!("pmm: DOUBLE FREE pa {:#x} — halting", pa);
        halt();
    }

    BITMAP[w] &= !(1 << b);
    FREE_COUNT += 1;
    true
}

/* ============================================================
    pub fn smoke() — дымовой тест PMM. Без изменений логики:
    сценарий остался прежним (тройной alloc, realloc, двойной free).
    ============================================================ */
pub fn smoke() {
    let a = alloc_frame().expect("pmm: smoke alloc #1 failed");
    let b = alloc_frame().expect("pmm: smoke alloc #2 failed");
    let c = alloc_frame().expect("pmm: smoke alloc #3 failed");

    crate::println!("pmm smoke: a={:#x} b={:#x} c={:#x}", a, b, c);

    assert!(
        a % FRAME_SIZE == 0 && b % FRAME_SIZE == 0 && c % FRAME_SIZE == 0,
        "pmm: unaligned frame"
    );
    assert!(a != b && b != c && a != c, "pmm: duplicate frame");

    assert!(free_frame(b), "pmm: smoke free failed");
    let b2 = alloc_frame().expect("pmm: smoke realloc failed");
    assert_eq!(b2, b, "pmm: realloc returned wrong frame");
    crate::println!("pmm smoke: realloc OK {:#x}=={:#x}", b2, b);

    assert!(free_frame(b2), "pmm: smoke free #2 failed");
    /* Настоящий двойной free — ловушка регрессии: если дисциплина
       цела, free_frame_locked печатает DOUBLE FREE и halts, и управление
       сюда не возвращается. Если выломана — печать ниже докладывает
       «survived», и мы всё равно останавливаемся. */
    free_frame(b2);
    crate::println!("pmm smoke: FAIL — double free survived");
    halt();
}


/* ============================================================
    pub fn reserve_range(base_pa, size_bytes) — резерв кадров под
    initrd. Образ лежит в RAM с самого старта, PMM обязан считать
    его страницы занятыми, иначе рано или поздно раздаст их.
    Возвращает число реально зарезервированных кадров.
    ============================================================ */
pub fn reserve_range(base_pa: u64, size_bytes: u64) -> usize {
    let daif = pmm_lock();
    let mut n: u64 = 0;
    unsafe {
        let base  = ram_base() as u64;
        let total = frames_total() as u64;
        let fsz   = FRAME_SIZE as u64;

        /* Образ до начала RAM: резерв невозможен — отказ, не трогаем
        карту (иначе заворот в вычислении first даст выход
        за границы BITMAP). */
        if base_pa < base || size_bytes == 0 {
            pmm_unlock(daif);
            return 0;
        }

        /* Границы в номерах фреймов; всё за пределами фактической
        RAM игнорируем — резерв не может расширить карту. */
        let first = (base_pa - base) / fsz;
        let last  = ((base_pa + size_bytes - base) + fsz - 1) / fsz;
        let last  = if last > total { total } else { last };

        let mut f = first;
        while f < last {
            let w = (f / 64) as usize;
            let b = (f % 64) as usize;
            if BITMAP[w] & (1u64 << b) == 0 {
                BITMAP[w] |= 1u64 << b;
                FREE_COUNT -= 1;
                n += 1;
            }
            f += 1;
        }
    }
    pmm_unlock(daif);
    crate::println!(
        "[PMM] initrd reserved: frames={} (0x{:08x}..0x{:08x})",
        n, base_pa, base_pa + size_bytes
    );
    n as usize
}