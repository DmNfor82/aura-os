#![no_std]
#![no_main]

mod arch;
mod config;
mod lock;
mod sched;
mod ipc;
mod caps;
mod smp;
mod dtb;
mod ep;
mod supervisor;

pub mod pmm;
pub mod user;
pub mod elf;
pub mod initrd;

use core::arch::global_asm;
use core::panic::PanicInfo;
use crate::arch::aarch64::{irq, timer};
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "trace")]
macro_rules! trace {
    ($($arg:tt)*) => { crate::println!($($arg)*) }
}
#[cfg(not(feature = "trace"))]
macro_rules! trace {
    ($($arg:tt)*) => {}
}

static PANICKED: AtomicBool = AtomicBool::new(false);


const TOK_B:       u64 = 0;   // CAP_SEND → B (endpoint=1)
const TOK_RECV:    u64 = 1;   // CAP_RECV

#[allow(dead_code)]
const TOK_LOG:  u64 = 2;
const TOK_CONSOLE: u64 = 3;   // CAP_SEND → console (endpoint=3)

const EP_B:       u64 = 1;
const EP_CONSOLE: u64 = 3;

global_asm!(include_str!("arch/aarch64/boot.S"));

#[no_mangle]
pub extern "C" fn report_exception(esr: u64, far: u64, elr: u64) {
    crate::println!("[FATAL] Exception!");
    crate::println!("  ESR={:#018x}", esr);
    crate::println!("  FAR={:#018x}", far);
    crate::println!("  ELR={:#018x}", elr);
    unsafe { core::arch::asm!("msr daifset, #0xF"); }
    loop { core::hint::spin_loop(); }
}

pub fn panicked() -> bool {
    PANICKED.load(Ordering::Acquire)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    unsafe { core::arch::asm!("msr daifset, #0xF"); }
    if !PANICKED.swap(true, Ordering::SeqCst) {
        match info.location() {
            Some(l) => crate::println!("[PANIC] {}:{}: {}", l.file(), l.line(), info),
            None    => crate::println!("[PANIC] loc=None: {}", info),
        }
    }
    loop { core::hint::spin_loop(); }
}

fn task_a() -> ! {
    let mut n: u64 = 1;
    loop {
        trace!("[A] Итерация {}", n);

        // 1. send(B, n) — TOK_B = slot 0, endpoint=1
        let ok_b: u64;
        unsafe {
            core::arch::asm!("svc #3",
                inout("x0") EP_B => ok_b,
                in("x1") n,
                in("x2") TOK_B);
        }
        if ok_b == crate::ipc::IPC_OK {
            trace!("[A] sent {} to B", n);
        }

        // 2. send(console, n % 10) — одна цифра, чтобы add x1, x0, #48 дал '0'..'9'
        let ok_c: u64;
        unsafe {
            core::arch::asm!("svc #3",
                inout("x0") EP_CONSOLE => ok_c,
                in("x1") n % 10,
                in("x2") TOK_CONSOLE);
        }
        if ok_c == crate::ipc::IPC_OK {
            trace!("[A] sent {} to console", n % 10);
        }

        unsafe { core::arch::asm!("svc #1", in("x0") 2); }
        n += 1;
        unsafe { core::arch::asm!("svc #0"); }
    }
}

fn task_b() -> ! {
    loop {
        trace!("[B] Ожидание сообщения");
        let m: u64;
        let denied: u64;
        unsafe {
            core::arch::asm!("svc #4",
                out("x0") m,
                in("x1") TOK_RECV,
                out("x2") denied);
        }
        if denied == 1 {
            crate::println!("[B] recv denied, sleeping forever");
            loop {
                unsafe { core::arch::asm!("svc #1", in("x0") 1_000_000u64); }
            }
        }
        crate::println!("[B] recv {}", m);
        unsafe { core::arch::asm!("svc #0"); }
    }
}


fn grant_task_a(id: usize) {
    crate::caps::grant_send(id, 0, EP_B as usize);          // slot 0 → B
    crate::caps::grant(id, 1, crate::caps::CAP_RECV, crate::caps::RIGHT_EXEC);
    crate::caps::grant(id, 2, crate::caps::CAP_LOG,  crate::caps::RIGHT_EXEC);
    crate::caps::grant_send(id, 3, EP_CONSOLE as usize);    // slot 3 → console
}

fn grant_task_b(id: usize) {
    crate::ep::reassign(crate::ep::EP_B, id);   // 21b: владение endpoint'ом B
    crate::caps::grant_send(id, 0, 1);
    crate::caps::grant(id, 1, crate::caps::CAP_RECV, crate::caps::RIGHT_EXEC);
    crate::caps::grant(id, 2, crate::caps::CAP_LOG,  crate::caps::RIGHT_EXEC);
}

#[no_mangle]
pub extern "C" fn kernel_main() {
    trace!("AuraCore 0.1 - microkernel, AArch64");

    trace!("[INIT] MMU init...");
    crate::arch::aarch64::mmu::init();
    crate::arch::aarch64::mmu::enable();

    trace!("[INIT] Device Tree...");
    crate::dtb::init();

    trace!("[INIT] IRQ & Timer...");
    irq::init();
    timer::init();
    irq::enable_irqs();

    trace!("[INIT] PMM init...");
    extern "C" { static _end: u8; }
    let kernel_end = core::ptr::addr_of!(_end) as usize;
    crate::pmm::init_from(crate::dtb::ram_base(), crate::dtb::ram_size(), kernel_end);

    assert!(crate::dtb::ram_base() != 0, "RAM base not found");
    assert!(crate::dtb::ram_size() != 0, "RAM size not found");

    match initrd::detect() {
        Some(img) => {
            crate::pmm::reserve_range(img.base_pa, img.size as u64);
            initrd::store(img);
            println!("[INITRD] найден: PA=0x{:08x} size={}", img.base_pa, img.size);
            for n in [b"u" as &[u8], b"console", b"sup", b"m"] {
                match initrd::blob(&img, n) {
                    Some((pa, len)) => println!("[INITRD] {} @ 0x{:08x} size={}",
                        core::str::from_utf8(n).unwrap_or("?"), pa, len),
                    None => println!("[INITRD] {} — не найден", core::str::from_utf8(n).unwrap_or("?")),
                }
            }
        }
        None => println!("[INITRD] не найден в /chosen — проверьте -initrd"),
    }

    trace!("[TEST] SVC smoke test...");
    unsafe { core::arch::asm!("svc #0"); }
    crate::println!("[OK] Survived SVC test");

    crate::arch::aarch64::mmu::probe();

    trace!("[INIT] SMP boot...");
    crate::smp::boot_secondary();

    // 23b: запуск программ — манифест из initrd, fallback — встроенный список.
    // spawn_prog делает всё: кадры → ELF (каскад) → spawn → таблицы → привязка.
    crate::println!("[USER] Запуск программ...");
    let ta = sched::spawn(task_a);
    let tb = sched::spawn_on(task_b, 1);

    // 23c: реестр спавна — копии имён (без ловушек lifetime) + task id.
    let mut names: [[u8; 32]; 8] = [[0; 32]; 8];
    let mut ids:   [usize; 8]    = [0; 8];
    let mut nspawned = 0usize;
    macro_rules! reg { ($name:expr, $t:expr) => {{
        let nm: &[u8] = $name;
        names[nspawned][..nm.len()].copy_from_slice(nm);
        ids[nspawned] = $t; nspawned += 1;
    }} }

    let (mut tu, mut tc, mut tm): (Option<usize>, Option<usize>, Option<usize>)
        = (None, None, None);
    let mut tvirq: Option<usize> = None;
    let mut tvrtc: Option<usize> = None;
    let mut tsup: Option<usize> = None;

    // Путь 1: манифест из initrd.
    if let Some(img) = crate::initrd::get() {
        if let Some(m) = crate::initrd::manifest(&img) {
            crate::println!("[MANIFEST] записей: {}", m.len());
            for (idx, e) in m.iter().enumerate() {
                let name = crate::initrd::entry_name(e);
                if name.is_empty() {
                    crate::println!("[MANIFEST] запись {}: пустое имя — пропуск", idx);
                    continue;
                }
                match crate::user::spawn_prog_by_name(name, e.cpu as usize) {
                    Some(t) => {
                        reg!(name, t);
                        if name == b"sup"
                            || e.flags & crate::initrd::MAN_ROLE_SUP != 0
                        {
                            tsup = Some(t);
                        }
                        match name {
                            b"u"       => tu = Some(t),
                            b"console" => tc = Some(t),
                            b"m"       => tm = Some(t),
                            b"virq"    => tvirq = Some(t),
                            b"vrtc"    => tvrtc = Some(t),
                            _ => {}
                        }
                    }
                    None => crate::println!("[MANIFEST] {} — нет описи в ядре, пропуск",
                        core::str::from_utf8(name).unwrap_or("?")),
                }
            }
        }
    }

    // Путь 2: fallback — встроенный список PROG_* (старый образ / нет образа).
    if tu.is_none() && tc.is_none() && tm.is_none() && tsup.is_none() {
        crate::println!("[MANIFEST] нет — fallback на встроенный список");
        tu   = Some(crate::user::spawn_prog(&crate::user::PROG_U,       0));
        tc   = Some(crate::user::spawn_prog(&crate::user::PROG_CONSOLE, 2));
        tm   = Some(crate::user::spawn_prog(&crate::user::PROG_M,       1));
        tsup = Some(crate::user::spawn_prog(&crate::user::PROG_SUP,     0));
        reg!(b"u" as &[u8], tu.unwrap());
        reg!(b"console" as &[u8], tc.unwrap());
        reg!(b"m" as &[u8], tm.unwrap());
        reg!(b"sup" as &[u8], tsup.unwrap());
    }

    // Супервизор обязателен: если манифест был без ROLE_SUP — досылаем PROG_SUP.
    let tsup = match tsup {
        Some(t) => t,
        None => {
            crate::println!("[SUP] манифест без ROLE_SUP — fallback на PROG_SUP");
            let t = crate::user::spawn_prog(&crate::user::PROG_SUP, 0);
            reg!(b"sup" as &[u8], t);
            t
        }
    };
    crate::supervisor::set_sup_id(tsup);

    // 23c: гранты — из initrd, каскад на builtin-таблицу. Один цикл на оба пути.
    let mut gsrc: &str = "builtin";
    let grants: &[crate::initrd::GrantEntry] = match crate::initrd::get()
        .and_then(|img| crate::initrd::grants(&img))
    {
        Some(g) => { gsrc = "initrd"; g }
        None    => &crate::initrd::BUILTIN_GRANTS,
    };
    let mut nagranted = 0usize;
    for g in grants {
        let gname = crate::initrd::grant_name(g);
        let mut found: Option<usize> = None;
        for i in 0..nspawned {
            if names[i][..gname.len()] == *gname && names[i][gname.len()] == 0 {
                found = Some(ids[i]);
                break;
            }
        }
        match found {
            Some(t) => {
                if crate::initrd::grant_apply(g, t) {
                    nagranted += 1;
                } else {
                    crate::println!("[GRANT] {}: неизвестный kind={}",
                        core::str::from_utf8(gname).unwrap_or("?"), g.kind);
                }
            }
            None => crate::println!("[GRANT] {} — задача не запущена",
                core::str::from_utf8(gname).unwrap_or("?")),
        }
    }
    crate::println!("[GRANT] применено: {} (источник: {})", nagranted, gsrc);

    // 21b: владение endpoint'ом консоли (реестр endpoint'ов).
    if let Some(tc) = tc {
        crate::ep::reassign(crate::ep::EP_CONSOLE, tc);
        crate::ep::dump();
    }

    // Гранты kernel-задач A и B — вне манифеста: A/B не user-программы.
    grant_task_a(ta);
    grant_task_b(tb);

    // MMIO-капа консоли — только если консоль запущена.
    if let Some(tc) = tc {
        assert!(crate::caps::check_mmio(tc, 1, 0x0900_0000, 0x1000),
            "caps: console CAP_MMIO missing");
    }

    crate::supervisor::register(tb, task_b, Some(grant_task_b));

    if let Some(tc) = tc { sched::start(tc); }
    sched::start(tb);
    sched::start(ta);
    if let Some(tu) = tu { sched::start(tu); }
    if let Some(tm) = tm { sched::start(tm); }
    sched::start(tsup);

    // Шаг 22: virq стартует после грантов — RXIM включается драйвером сам.
    if let Some(tv) = tvirq {
        // Фаза C: регистрация в супервизоре ДО старта — рестарт возможен.
        // 22-фикс: маршрутизация SPI 33 — только когда драйвер точно есть
        crate::arch::aarch64::irq::uart_gic_fix();
        crate::supervisor::register_user(tv, &crate::user::PROG_VIRQ,
                                         crate::user::grants_virq);
        sched::start(tv);
    }
    // Шаг 26: vrtc — второй драйвер, старт после грантов, как virq.
    if let Some(tr) = tvrtc {
        // 26-фикс: маршрутизация SPI 34 — только когда драйвер точно есть
        crate::arch::aarch64::irq::vrtc_gic_fix();
        crate::supervisor::register_user(tr, &crate::user::PROG_VRTC,
                                         crate::user::grants_vrtc);
        sched::start(tr);
    }

    crate::println!("[INIT] Initialization complete");
    for i in 0..crate::sched::task_count() {
        println!("[INIT] task {} state={}", i, crate::sched::ld_state(i));
    }
    crate::println!("Active tasks: {}", sched::task_count());

    trace!("[INIT] Starting scheduler...");
    unsafe { core::arch::asm!("svc #0"); }
    loop { core::hint::spin_loop(); }

}