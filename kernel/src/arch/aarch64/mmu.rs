/* ============================================================
   src/arch/aarch64/mmu.rs — MMU: включение трансляции адресов
   и базовая конфигурация памяти.
   Шаг 19a: per-task таблицы. Глобальный L1 остаётся корнем
   kernel-задач; каждая user-задача получает собственный L1
   (копия kernel-слотов 0..8 + собственный слот 8 → L2 → L3),
   выданный из PMM. Маппинг пишется в таблицы конкретной задачи,
   а не в общие. Enforcement CAP_MMIO теперь в MMU: UART VA
   существует только в таблицах console.
   ============================================================ */

use core::arch::asm;

//константы формата дескприптора stage-1 (VMSAv8-64)
const D_VALID: u64 = 1 << 0;          /* бит [0]: дескриптор валиден */
const D_TABLE: u64 = 1 << 1;          /* бит [1]: 1 = указатель на таблицу */

// Атрибуты блока/страницы
const ATTR_NORMAL: u64 = 0;           /* AttrIndx = 0 → attr0 (Normal) */
const ATTR_DEVICE: u64 = 1;           /* AttrIndx = 1 → attr1 (Device)  */

const AF: u64 = 1 << 10;              /* Access Flag: без него fault на КАЖДОМ доступе */
const AP_RW_EL1: u64 = 0;             /* bits[7:6] = 00: RW, только привилегированный уровень */
const SH_INNER: u64 = 3 << 8;         /* bits[9:8] = 11: Inner Shareable — для RAM */
const SH_OUTER: u64 = 2 << 8;         /* bits[9:8] = 10: Outer Shareable — для устройств */
const UXN: u64 = 1 << 54;

const TABLE_ENTRIES: usize = 512;

//Таблицы страниц
#[repr(C, align(4096))]               /* выравнивание — требование VMSAv8-64 */
struct Table([u64; TABLE_ENTRIES]);

static mut L1:       Table = Table([0; TABLE_ENTRIES]);   /* корень */
static mut L2_ALIAS: Table = Table([0; TABLE_ENTRIES]);   /* окно алиаса, уровень 2 */
static mut L3_ALIAS: Table = Table([0; TABLE_ENTRIES]);   /* окно алиаса, уровень 3 */

static mut PROBE_CELL: u64 = 0;
const PROBE_MAGIC: u64 = 0xA0AA_0000_1234_5678;

const OA_MASK: u64 = 0x0000_FFFF_FFFF_F000;

//формирование дескриптора блока
fn block_desc(base: u64, attr: u64, inner: bool) -> u64 {
      let sh: u64 = if inner { SH_INNER } else { SH_OUTER };
      D_VALID | (base & OA_MASK) | (attr << 2) | AP_RW_EL1 | sh | AF | UXN
}

//формирование дескриптора страницы
fn page_desc(base: u64, attr: u64, inner: bool) -> u64 {
      let sh: u64 = if inner { SH_INNER } else { SH_OUTER };
      D_VALID | D_TABLE | (base & OA_MASK) | (attr << 2) | AP_RW_EL1 | sh | AF | UXN
}

//формирование дескриптора таблицы
fn table_desc(addr: usize) -> u64 {
      D_VALID | D_TABLE | (addr as u64)
}

// Вычисление алиас-VA
pub fn alias_va(pa: usize) -> usize {
      0x8000_0000 | (pa & 0x1F_FFFF)
}

// Инициализация таблиц страниц
pub fn init() {
   unsafe {
      
      let l1 = core::ptr::addr_of_mut!(L1);
      let l2 = core::ptr::addr_of_mut!(L2_ALIAS);
      let l3 = core::ptr::addr_of_mut!(L3_ALIAS);

      // L1[0]: устройства (первый ГБ)
      (*l1).0[0] = block_desc(0, ATTR_DEVICE, false);

      // L1[1]: RAM ядра
      (*l1).0[1] = block_desc(0x4000_0000, ATTR_NORMAL, true);

      // L1[2]: указатель на L2_ALIAS
      (*l1).0[2] = table_desc(core::ptr::addr_of!(L2_ALIAS) as usize);

      // L2_ALIAS[0]: указатель на L3_ALIAS
      (*l2).0[0] = table_desc(core::ptr::addr_of!(L3_ALIAS) as usize);

      // L3: страница с PROBE_CELL
      let pa = core::ptr::addr_of!(PROBE_CELL) as usize;
      let idx = (pa >> 12) & 0x1FF;
      (*l3).0[idx] = page_desc((pa & !0xFFF) as u64, ATTR_NORMAL, true);

      // Диагностика адресов таблиц
      crate::println!(
         "mmu: L1={:#x} L2={:#x} L3={:#x}",
         core::ptr::addr_of!(L1) as usize,
         core::ptr::addr_of!(L2_ALIAS) as usize,
         core::ptr::addr_of!(L3_ALIAS) as usize,
      );
   }
}
   
// Включение MMU EL1
pub fn enable() {
      unsafe {
         // Настройка MAIR и TCR
         let mair: u64 = 0xFF | (0x04 << 8);
         let tcr: u64 = 25
            | (0b01 << 8)
            | (0b01 << 10)
            | (0b11 << 12)
            | (1 << 23)
            | (0b010 << 32);

         /* Печатаем литералы ДО включения — на этом месте лог живёт,
            даже если дальше что-то пойдёт не так. */
         crate::println!("mmu on: mair={:#x} tcr={:#x}", mair, tcr);

         asm!("msr mair_el1, {}", in(reg) mair);
         asm!("msr tcr_el1, {}", in(reg) tcr);

         // Настройка TTBR0
         let ttbr = core::ptr::addr_of!(L1) as usize as u64;
         asm!("msr ttbr0_el1, {}", in(reg) ttbr);

         // Синхронизация и включение MMU
         asm!("dsb sy");
         asm!("isb");

         let mut s: u64;
         asm!("mrs {}, sctlr_el1", out(reg) s);
         s |= (1 << 0) | (1 << 2) | (1 << 12);
         asm!("msr sctlr_el1, {}", in(reg) s);
         asm!("isb");

         /* Первый вывод ЧЕРЕЗ трансляцию — сам по себе тест MMU. */
         crate::println!("mmu live");
      }
}

// Проверка трансляции
pub fn probe() {
   unsafe {
      let pa = core::ptr::addr_of!(PROBE_CELL) as usize;

      // Запись через физический адрес
      (pa as *mut u64).write_volatile(PROBE_MAGIC);

      // Чтение через алиас
      let va = alias_va(pa);
      let v = (va as *const u64).read_volatile();

      /* Шаг 3: сверка. В лог — и в случае успеха, и в случае несовпадения. */
      if v == PROBE_MAGIC {
         crate::println!(
               "mmu probe OK: {:#x} seen through alias {:#x}",
               v, va
         );
      } else {
         crate::println!("mmu probe FAIL: {:#x} != {:#x}", v, PROBE_MAGIC);
      }
   }
}
   
// Настройки для user-space
pub const USER_BASE: usize = 0x2_0000_0000;
const AP_RW_ALL: u64 = 0b01 << 6;
const AP_RO_ALL: u64 = 0b11 << 6;
const PXN: u64 = 1 << 53;      /* неисполнимо из EL1 */

// Дескриптор страницы с правами EL0
fn page_desc_user(base: u64, attr: u64, ap: u64, exec: bool) -> u64 {
      D_VALID | D_TABLE | (base & OA_MASK) | (attr << 2) | ap
         | SH_INNER | AF | PXN
         | if exec { 0 } else { UXN }
}

/// Корень kernel-трансляции: глобальный L1. Для переключения в
/// schedule_locked, когда следующая задача — kernel (A/B) или idle.
pub fn kernel_ttbr() -> u64 {
   core::ptr::addr_of!(L1) as usize as u64
}

/// Создать таблицы задачи: L1 (копия kernel-слотов 0..8) + L2 + L3 из PMM.
/// Вызывается ДО старта задачи (задача скрыта, пикер её не видит) —
/// активация TTBR0 происходит только в schedule_locked.
/// Возвращает (L1, L2, L3) в PA — их хранит sched, а не mmu.
pub fn init_task_tables(task: usize) -> (usize, usize, usize) {
   unsafe {
       let l1 = crate::pmm::alloc_frame().expect("mmu: no L1 frame for task");
       let l2 = crate::pmm::alloc_frame().expect("mmu: no L2 frame for task");
       let l3 = crate::pmm::alloc_frame().expect("mmu: no L3 frame for task");
       for pa in [l1, l2, l3] {
           let p = pa as *mut u64;
           for i in 0..TABLE_ENTRIES {
               p.add(i).write_volatile(0);
           }
       }

       /* Копия kernel-слотов 0..8: пока TTBR0 указывает на таблицы
          user-задачи, ядро обязано видеть identity RAM (L1[1]),
          устройства (L1[0], включая UART для println) и алиас (L1[2]).
          Без копии первый же SVC из EL0 уронит ядро на чтении .bss. */
       let src = core::ptr::addr_of!(L1) as *const u64;
       let dst = l1 as *mut u64;
       for i in 0..8 {
           dst.add(i).write_volatile(src.add(i).read_volatile());
       }

       /* USER_BASE >> 30 = 8: слот L1[8]. Все user-VA сейчас в первом
          2MB-регионе → L2[0] → L3. Расширение за 2MB — будущий шаг. */
       dst.add(USER_BASE >> 30).write_volatile(table_desc(l2));
       let l2p = l2 as *mut u64;
       l2p.add(0).write_volatile(table_desc(l3));

       crate::println!(
           "mmu: task {} tables L1={:#x} L2={:#x} L3={:#x}",
           task, l1, l2, l3
       );
       (l1, l2, l3)
   }
}

/// Вернуть таблицы задачи в PMM. Вызывается из kill_current ПОСЛЕ
/// переключения на следующую задачу (TTBR0 уже не указывает на них).
pub fn free_task_tables(pt: (usize, usize, usize)) {
   for pa in [pt.0, pt.1, pt.2] {
       if pa != 0 && !crate::pmm::free_frame(pa) {
           crate::println!("mmu: free_task_tables DOUBLE FREE? pa={:#x}", pa);
       }
   }
}

/// Маппинг страницы Normal в таблицы конкретной задачи.
pub fn user_map_task(pt: (usize, usize, usize), va: usize, pa: usize,
                     exec: bool, writable: bool) {
    let (_, _, l3) = pt;
    let ap = if writable { AP_RW_ALL } else { AP_RO_ALL };
    unsafe {
        (l3 as *mut u64).add((va >> 12) & 0x1FF)
            .write_volatile(page_desc_user((pa & !0xFFF) as u64, ATTR_NORMAL, ap, exec));
        /* Дисциплина шага 11: новая трансляция должна дойти до железа.
           На момент setup задача ещё не бежала — TLBI в основном гигиена,
           но пропустить её нельзя: TLB мог закэшировать промах по VA. */
        asm!("dsb ish");
        asm!("tlbi vmalle1");
        asm!("isb");
    }
}

/// Маппинг device-страницы в таблицы конкретной задачи.
/// Гард остаётся: нельзя выдать в user-пространство PA из RAM
/// (обход CAP_MMIO через карту памяти) и VA вне user-окна.
pub fn user_map_device_task(pt: (usize, usize, usize), va: usize, pa: usize) -> bool {
   if pa >= crate::config::RAM_BASE
       && pa < crate::config::RAM_BASE + crate::config::RAM_SIZE {
       return false;
   }
   if va < USER_BASE || va >= USER_BASE + 0x4000_0000 {
       return false;
   }
   let (_, _, l3) = pt;
   unsafe {
       (l3 as *mut u64).add((va >> 12) & 0x1FF).write_volatile(
           page_desc_user((pa & !0xFFF) as u64, ATTR_DEVICE, AP_RW_ALL, false)
       );
       asm!("dsb ish");
       asm!("tlbi vmalle1");
       asm!("isb");
   }
   true
}



   
