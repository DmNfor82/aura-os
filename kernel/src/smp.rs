/* ============================================================
src/smp.rs — шаги 13a–13d + 14г + 15 (8 ядер).
PSCI CPU_ON через HVC (кондуит QEMU 10.2 virt), точка входа —
smp_entry из boot.S. Per-CPU через TPIDR_EL1. Замки: cross-core
тест на ldaxr/stxr. 13d: вторичное ядро входит в планировщик
через svc #0 — первая задача с affinity==cpu начинает жить там.

Шаг 15: started — каркас на NUM_CPUS, а не [bool; 8] литерально.
Фактическое число ядер — из dtb::cpu_count(), ограничено
каркасом. idle на wfe без sevl: sevl поднимал event локально,
wfe просыпался мгновенно, IRQ терялись (баг 13d).
============================================================ */

/// Объём каждой доли теста замка.
const LOCK_TEST_N: u64 = 50_000;

extern "C" {
    fn smp_entry();
}

/// Выполнить PSCI CPU_ON (кондуит HVC — дефолт QEMU 10.2 virt).
pub fn cpu_on(target: u64, entry: usize, ctx: u64) -> u64 {
    let ret: u64;
    unsafe {
        core::arch::asm!(
            "movz x0, #0x0003",
            "movk x0, #0xC400, lsl #16",  /* x0 = PSCI_CPU_ON */
            "hvc #0",                     /* кондуит HVC: дефолт QEMU 10.2 virt */
            in("x1") target,
            in("x2") entry as u64,        /* identity: VA==PA */
            in("x3") ctx,
            out("x0") ret,
        );
    }
    ret
}

/* --- Общий счётчик теста замка --- */
static mut LOCK_TEST: u64 = 0;

/// Инкрементировать счётчик n раз под тестовым замком.
fn lock_test_inc(n: u64) {
    for _ in 0..n {
        unsafe {
            // Сохраняем daif при захвате замка
            let daif = core::ptr::addr_of!(crate::lock::UART_LOCK).as_ref().unwrap().lock();
            let v = core::ptr::addr_of!(LOCK_TEST).read_volatile();
            core::ptr::addr_of_mut!(LOCK_TEST).write_volatile(v + 1);
            // Передаём daif при освобождении замка
            core::ptr::addr_of!(crate::lock::UART_LOCK).as_ref().unwrap().unlock(daif);
        }
    }
}

/// Поднять все вторичные ядра (шаг 14г).
/// Число ядер — из дерева; каркас NUM_CPUS ограничивает сверху.
/// Отказ cpu_on не фатален: ядро продолжит на меньшем числе
/// (graceful), флаг рукопожатия ждём только от поднятых.
pub fn boot_secondary() {
    let mut n = crate::dtb::cpu_count();
    let max = crate::config::NUM_CPUS;
    if n > max {
        crate::println!("[SMP] дерево даёт {} ядер, каркас {} — работаем на каркасе", n, max);
        n = max;
    }
    crate::println!("[SMP] ядер из дерева: {}", n);

    let mut started = [false; crate::config::NUM_CPUS];
    let mut woken: usize = 1; /* cpu0 жив по определению */
    for cpu in 1..n {
        let mpidr = crate::dtb::cpu_mpidr(cpu);
        let ret = cpu_on(mpidr, smp_entry as *const () as usize, 0);
        if ret == 0 {
            started[cpu] = true;
            woken += 1;
        } else {
            crate::println!("[SMP] cpu_on cpu{} (mpidr 0x{:x}) failed: {}",
                cpu, mpidr, ret as i64);
        }
    }

    /* Своя доля cpu0 — параллельно с долями вторичных */
    lock_test_inc(LOCK_TEST_N);

    for cpu in 1..n {
        if started[cpu] {
            crate::config::wait_cpu_alive(cpu);
        }
    }

    /* Ожидание: свой вклад + по одному от каждого проснувшегося. */
    let expected = (woken as u64) * LOCK_TEST_N;
    let total = unsafe { core::ptr::addr_of!(LOCK_TEST).read_volatile() };
    crate::println!("[SMP] lock test total={} (expected {})", total, expected);
    if total == expected {
        crate::println!("[SMP] lock test OK");
    } else {
        crate::println!("[SMP] lock test FAILED: lost updates");
    }
    for cpu in 1..n {
        if started[cpu] {
            crate::println!("[SMP] cpu{} confirmed alive", cpu);
        }
    }
}

/// Общая точка входа любого вторичного ядра.
/// После MMU — перезарядить СВОЙ таймер (банковский), включить СВОЙ
/// GICC (банковские регистры), открыть прерывания, отметить
/// рукопожатие и войти в планировщик через svc #0.
#[no_mangle]
pub extern "C" fn secondary_main() {
    crate::arch::aarch64::mmu::enable();
    let cid = crate::config::current_cpu_id();
    let ct  = crate::config::current_task_id();
    crate::println!("[cpu{}] live: MMU on, percpu cpu_id={} current_task={}", cid, cid, ct);

    crate::arch::aarch64::timer::rearm();      /* таймер этого ядра */
    crate::arch::aarch64::irq::init_cpu();     /* GICC этого ядра */
    crate::arch::aarch64::irq::enable_irqs();
    crate::println!("[cpu{}] ticks enabled", cid);

    lock_test_inc(LOCK_TEST_N);
    crate::println!("[cpu{}] lock test: my share done", cid);
    crate::config::mark_cpu_alive(cid);
    crate::println!("[cpu{}] entering scheduler", cid);

    /* Вход в планировщик ПОВТОРЯЕМЫЙ. idle на wfe без sevl:
        sevl поднимал event локально, wfe просыпался мгновенно,
        IRQ терялись (баг 13d — 8 ядер его только усиливают). */
    loop {
        unsafe { core::arch::asm!("svc #0"); }
        unsafe { core::arch::asm!("wfe"); }
    }
}