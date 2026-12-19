/* ============================================================
   src/config.rs — параметры сборки ядра и per-CPU данные.
   Фактическое число ядер даёт DTB (dtb::cpu_count); каркас 
   ограничиваетсверху (graceful). 
   PERCPU0/PERCPU1 → массив PERCPU_BASE:
   boot.S вычисляет адрес блока ядра арифметикой из MPIDR,
   страйд берёт из PERCPU_STRIDE_SYM (урок бага №10 больше
   не применим — арифметика один раз определена здесь и в
   ассемблере вместе, значение синхронизировано компилятором).
   NUM_CPUS = 8 — типичный
   потолок не-флагманских ARM SoC (Helio G80 в Redmi 9 —
   ровно 8). Стеки вторичных ядер переехали из boot.S в Rust:
   размер теперь идёт от NUM_CPUS автоматически, рассинхронизация
   «поменял NUM_CPUS — забыл boot.S» исключена.
   ============================================================ */

/// Максимальное число логических CPU (КАРКАС, шаг 14г).
/// Фактическое число ядер поставляет Device Tree; каркас нужен
/// для компиляции per-CPU блоков и стеков вторичных ядер.
/// Прогон с -smp N (N <= NUM_CPUS) активирует N первых блоков.
pub const NUM_CPUS: usize = 8;

/// Фолбэк числа ядер при отказе дерева (graceful-путь шага 14г):
/// известное знание платформы QEMU virt со шага 13. Не путать с
/// каркасом NUM_CPUS: фолбэк — «сколько ядер, по нашему мнению,
/// есть», каркас — «сколько блоков скомпилировано».
pub const NUM_CPUS_FALLBACK: usize = 2;

const _: () = assert!(NUM_CPUS >= 1, "NUM_CPUS must be >= 1");
const _: () = assert!(NUM_CPUS <= 8, "NUM_CPUS > 8 needs per-CPU allocation rework");

/// Значение слота текущей задачи «никто не работает».
pub const INVALID_TASK: usize = usize::MAX;

#[repr(C)]
pub struct PerCpu {
    pub cpu_id:       usize,
    pub current_task: usize,
}

pub const PERCPU_STRIDE: usize = core::mem::size_of::<PerCpu>();

/* Страйд и раскладка массива — один контракт: если поля блока
   разъедутся, сборка падает здесь, а не в QEMU. */
const _: () = assert!(core::mem::size_of::<PerCpu>() == 16, "PerCpu layout drifted");

#[no_mangle]
pub static mut PERCPU_BASE: [PerCpu; NUM_CPUS] = [
    PerCpu { cpu_id: 0, current_task: INVALID_TASK },
    PerCpu { cpu_id: 1, current_task: INVALID_TASK },
    PerCpu { cpu_id: 2, current_task: INVALID_TASK },
    PerCpu { cpu_id: 3, current_task: INVALID_TASK },
    PerCpu { cpu_id: 4, current_task: INVALID_TASK },
    PerCpu { cpu_id: 5, current_task: INVALID_TASK },
    PerCpu { cpu_id: 6, current_task: INVALID_TASK },
    PerCpu { cpu_id: 7, current_task: INVALID_TASK },
];

/// Значение страйда для ассемблера (smp_entry): ненулевая
/// инициализация → живёт в .data, bss-обнуление не трогает.
#[no_mangle]
pub static PERCPU_STRIDE_SYM: u64 = PERCPU_STRIDE as u64;


pub const CPU_STACK_SIZE: usize = 16 * 1024;

#[repr(C, align(16))]
pub struct CpuStack(pub [u8; CPU_STACK_SIZE]);

#[no_mangle]
pub static mut CPU_STACKS: [CpuStack; NUM_CPUS] =
    [const { CpuStack([0; CPU_STACK_SIZE]) }; NUM_CPUS];

/* Значение размера стека для ассемблера — по той же дисциплине,
   что PERCPU_STRIDE_SYM: .data, ненулевая инициализация,
   bss-обнуление не трогает. */
#[no_mangle]
pub static CPU_STACK_SIZE_SYM: u64 = CPU_STACK_SIZE as u64;

/* --- Доступ к per-CPU: единственный путь — через TPIDR_EL1 --- */
#[inline]
fn percpu_ptr() -> *mut PerCpu {
    let a: usize;
    unsafe { core::arch::asm!("mrs {}, tpidr_el1", out(reg) a); }
    a as *mut PerCpu
}

/// Текущая задача ЭТОГО ядра.
pub fn current_task_id() -> usize {
    unsafe { core::ptr::addr_of!((*percpu_ptr()).current_task).read_volatile() }
}

/// Записать текущую задачу ЭТОГО ядра.
pub fn set_current_task(task: usize) {
    unsafe { core::ptr::addr_of_mut!((*percpu_ptr()).current_task).write_volatile(task) }
}

/// Номер этого ядра (для диагностических печатей).
pub fn current_cpu_id() -> usize {
    unsafe { core::ptr::addr_of!((*percpu_ptr()).cpu_id).read_volatile() }
}

/* ============================================================
   Шаг 13a/14г: рукопожатие со вторичными ядрами.
   SMP_ALIVE[i] ставит ядро i после включения MMU и строки жизни;
   cpu0 ждёт флаг каждого проснувшегося вторичного. Замок на UART
   пришёл в 13c — рукопожатие сериализует вывод до его включения.
   ============================================================ */
static mut SMP_ALIVE: [u32; NUM_CPUS] = [0; NUM_CPUS];

pub fn mark_cpu_alive(cpu: usize) {
    unsafe {
        if cpu < NUM_CPUS {
            core::ptr::addr_of_mut!(SMP_ALIVE).write_volatile({
                let mut a = core::ptr::addr_of!(SMP_ALIVE).read_volatile();
                a[cpu] = 1;
                a
            });
        }
    }
}

pub fn wait_cpu_alive(cpu: usize) {
    loop {
        let v = unsafe { core::ptr::addr_of!(SMP_ALIVE).read_volatile()[cpu] };
        if v != 0 { return; }
        core::hint::spin_loop();
    }
}

/* ============================================================
   ПАМЯТЬ
   ============================================================ */

pub const RAM_BASE: usize = 0x4000_0000;
pub const RAM_SIZE: usize = 128 * 1024 * 1024;

pub const FRAME_SIZE: usize = 4096;

const _: () = assert!(RAM_BASE % FRAME_SIZE == 0, "RAM_BASE must be frame-aligned");
const _: () = assert!(RAM_SIZE % FRAME_SIZE == 0, "RAM_SIZE must be a whole number of frames");
const _: () = assert!(RAM_BASE + RAM_SIZE <= 0x8000_0000,
    "RAM does not fit in the identity 1GB block mapped by mmu::init (step 8)");

/* ============================================================
   ПЕРИФЕРИЯ QEMU virt (bootstrap-знания, до шага 14)
   ============================================================ */

pub const UART_BASE: usize = 0x0900_0000;
pub const GICD_BASE: usize = 0x0800_0000;
pub const GICC_BASE: usize = 0x0801_0000;