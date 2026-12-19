/* ============================================================
   src/dtb.rs — шаг 14: Device Tree Blob (FDT).
   Источник конфигурации железа вместо констант: RAM_BASE/RAM_SIZE
   для PMM, сверка UART-адреса, факт наличия arch-timer.

   Формат (flattened device tree, спецификация Devicetree):
   - заголовок: 10 полей u32, big-endian. Поле 0 — magic 0xd00dfeed,
     поле 1 — totalsize, поле 2 — off_dt_struct, поле 3 — off_dt_strings,
     поле 5 — version;
   - структурный блок: поток токенов u32 BE:
       1 = BEGIN_NODE (NUL-имя, выровненное на 4)
       2 = END_NODE
       3 = PROP (len u32, nameoff u32, значение с паддингом до 4)
       4 = NOP
       9 = END
   - строковый блок: NUL-имена свойств, nameoff — смещение в него.

   Выбор источника двухфазный: сначала x0 (сохранён в boot.S),
   затем 0x40000000 (bare-metal-размещение virt). Обе попытки —
   по magic; отказ дерева не фатален: прежние константы остаются
   страховкой (graceful, по образцу пути denial).
   ============================================================ */

   use core::sync::atomic::{AtomicU32, Ordering};

   const FDT_MAGIC: u32 = 0xd00dfeed;
   
   const FDT_BEGIN_NODE: u32 = 0x00000001;
   const FDT_END_NODE:   u32 = 0x00000002;
   const FDT_PROP:       u32 = 0x00000003;
   const FDT_NOP:        u32 = 0x00000004;
   const FDT_END:        u32 = 0x00000009;
   
   const DTB_FALLBACK: u64 = 0x40000000;   /* bare-metal-загрузка на virt */
   
   #[no_mangle]
   pub static mut DTB_X0: u64 = 1;   /* ненулевая инициализация -> .data */
   
   static mut RAM_BASE:  u64 = 0x40000000;   /* страховка на отказ дерева */
   static mut RAM_SIZE:  u64 = 0x08000000;
   static mut UART_BASE: u64 = 0x09000000;
   static mut TIMER_OK:  u64 = 0;
   
   pub static INTERRUPT_CELLS: AtomicU32 = AtomicU32::new(3);
   // Создаем отдельную структуру для методов
   pub struct InterruptCells;
   // Добавляем методы доступа
   impl InterruptCells {
       pub fn get() -> u32 {
           INTERRUPT_CELLS.load(Ordering::Relaxed)
       }
   
       pub fn set(value: u32) {
           INTERRUPT_CELLS.store(value, Ordering::Relaxed)
       }
   }
   
   /* --- Шаг 14г: CPU из дерева --- */
   /* Число узлов cpu@N в /cpus — заполняет parse(). 0 = дерево не найдено
      или узла /cpus нет: доступы ниже уходят в graceful-фолбэк. */
   static mut CPU_COUNT: usize = 0;
   /* MPIDR каждого узла cpu@N из его reg (на virt: Aff0 = номер). */
   static mut MPIDRS: [u64; 8] = [0; 8];
   
   /// Число ядер, которое сказала платформа.
   /// Дерево молчит или его нет — graceful-фолбэк: известное знание
   /// шага 13 (NUM_CPUS_FALLBACK из config), не каркас.
   pub fn cpu_count() -> usize {
       let n = unsafe { core::ptr::addr_of!(CPU_COUNT).read_volatile() };
       if n > 0 { n } else { crate::config::NUM_CPUS_FALLBACK }
   }
   
   /// MPIDR ядра по его номеру (индекс в порядке узлов дерева).
   /// Вне диапазона — сам номер (virt: Aff0 = номер), отказ не фатален.
   pub fn cpu_mpidr(i: usize) -> u64 {
       let n = unsafe { core::ptr::addr_of!(CPU_COUNT).read_volatile() };
       if i < n {
           unsafe { core::ptr::addr_of!(MPIDRS).read_volatile()[i] }
       } else {
           i as u64
       }
   }
   
   pub fn ram_base()  -> u64 { unsafe { core::ptr::addr_of!(RAM_BASE).read_volatile() } }
   pub fn ram_size()  -> u64 { unsafe { core::ptr::addr_of!(RAM_SIZE).read_volatile() } }
   pub fn uart_base() -> u64 { unsafe { core::ptr::addr_of!(UART_BASE).read_volatile() } }
   
   #[inline]
   fn be32(p: *const u8, off: usize) -> u32 {
       unsafe {
           let mut b = [0u8; 4];
           for i in 0..4 { b[i] = p.add(off + i).read_volatile(); }
           u32::from_be_bytes(b)
       }
   }
   
   /* NUL-строка: скопировать в буфер (с обрезкой), вернуть ИСТИННУЮ длину —
      она нужна для паддинга даже если имя длиннее буфера */
   unsafe fn rd_cstr(p: *const u8, off: usize, buf: &mut [u8]) -> usize {
       let mut l = 0usize;
       loop {
           let c = p.add(off + l).read_volatile();
           if c == 0 { return l; }
           if l < buf.len() - 1 { buf[l] = c; }
           l += 1;
       }
   }
   
   /* сравнение NUL-строки по адресу с литералом */
   unsafe fn cstr_eq(p: *const u8, lit: &[u8]) -> bool {
       for i in 0..lit.len() {
           if p.add(i).read_volatile() != lit[i] { return false; }
       }
       p.add(lit.len()).read_volatile() == 0
   }
   
   fn slice_starts_with(buf: &[u8], lit: &[u8]) -> bool {
       buf.len() >= lit.len() && &buf[..lit.len()] == lit
   }
   
   /* подстрока в значении свойства (compatible — это NUL-список строк) */
   unsafe fn contains(p: *const u8, len: usize, lit: &[u8]) -> bool {
       if lit.len() > len { return false; }
       for i in 0..=(len - lit.len()) {
           let mut ok = true;
           for j in 0..lit.len() {
               if p.add(i + j).read_volatile() != lit[j] { ok = false; break; }
           }
           if ok { return true; }
       }
       false
   }
   
   /* Разбор reg: addr_cells ячеек u32 BE -> база, затем size_cells -> размер */
   unsafe fn reg_cells(p: *const u8, len: usize, ac: u32, sc: u32) -> Option<(u64, u64)> {
       if (ac as usize + sc as usize) * 4 > len { return None; }
       let mut addr = 0u64;
       for i in 0..ac as usize { addr = (addr << 32) | be32(p, i * 4) as u64; }
       let mut size = 0u64;
       for i in 0..sc as usize { size = (size << 32) | be32(p, ac as usize * 4 + i * 4) as u64; }
       Some((addr, size))
   }
   
   fn st_ram(b: u64, s: u64) {
       unsafe {
           core::ptr::addr_of_mut!(RAM_BASE).write_volatile(b);
           core::ptr::addr_of_mut!(RAM_SIZE).write_volatile(s);
       }
   }
   fn st_uart(b: u64) { unsafe { core::ptr::addr_of_mut!(UART_BASE).write_volatile(b); } }
   fn st_timer()      { unsafe { core::ptr::addr_of_mut!(TIMER_OK).write_volatile(1); } }
   
   /* ШАГ 14Д: IntID non-secure физического таймера (PPI 14 → 14+16=30 на virt).
      0 = «дерево не сказало» — сигнальное значение для фолбэка. */
   static mut TIMER_IRQ_ID: u32 = 0;
   
   /* clock-frequency узла таймера. 0 = свойства нет. */
   static mut TIMER_FREQ: u32 = 0;
   
   fn st_timer_irq(id: u32) {
       unsafe {
           core::ptr::addr_of_mut!(TIMER_IRQ_ID).write_volatile(id);
       }
   }
   
   fn st_timer_freq(f: u32) {
       unsafe {
           core::ptr::addr_of_mut!(TIMER_FREQ).write_volatile(f);
       }
   }
   
   /// IntID таймера из дерева; 0 — дерево не сказало.
   pub fn timer_irq() -> u32 {
       unsafe { core::ptr::addr_of!(TIMER_IRQ_ID).read_volatile() }
   }
   
   /// Частота из дерева; 0 — свойства нет.
   pub fn timer_freq() -> u32 {
       unsafe { core::ptr::addr_of!(TIMER_FREQ).read_volatile() }
   }
   
   /// Точка входа: зонд и разбор. Вызывается с cpu0 после включения MMU.
   pub fn init() {
       let x0 = unsafe { core::ptr::addr_of!(DTB_X0).read_volatile() };
       crate::println!("[DTB] probe: x0=0x{:x}", x0);
   
       /* двухфазный зонд: x0, затем начало RAM */
       let mut pa: u64 = 0;
       if x0 != 0 && be32(x0 as *const u8, 0) == FDT_MAGIC {
           pa = x0;
       } else if be32(DTB_FALLBACK as *const u8, 0) == FDT_MAGIC {
           pa = DTB_FALLBACK;
       }
       if pa == 0 {
           crate::println!("[DTB] дерева нет ни в x0, ни по 0x{:x} — работаем на константах", DTB_FALLBACK);
           return;
       }
       crate::println!("[DTB] источник: PA 0x{:x}", pa);
       parse(pa);
   }
   
   fn parse(pa: u64) {
       let p = pa as *const u8;
   
       let total      = be32(p, 4)  as usize;
       let off_struct = be32(p, 8)  as usize;
       let off_str    = be32(p, 12) as usize;
       let version    = be32(p, 20);
       crate::println!("[DTB] magic OK, total={}B, off_struct=0x{:x}, version={}", total, off_struct, version);
   
       let mut pos = off_struct;
       let mut depth: usize = 0;
       let mut namebuf = [0u8; 64];  /* скретч: имя любого узла */
       let mut node2 = [0u8; 64];    /* имя узла уровня 2 — защищено от затирания глубокими узлами */
   
       let mut _n2len = 0usize;
       let mut is_mem = false;
       let mut is_uart = false;
       let mut is_timer = false;     /* Шаг 14д: узел таймера */
       let mut ac: u32 = 2;          /* уточняются из корня при проходе */
       let mut sc: u32 = 2;
       /* Шаг 14г: скан /cpus. Свой стейс ячеек: узел /cpus несёт свои
          #address-cells/#size-cells (на virt: 1 и 0), не корневые. */
       let mut is_cpus = false;
       let mut in_cpu = false;
       let mut cur_cpu: usize = 0;
       let mut ac_cpus: u32 = 2;     /* свойства /cpus придут ДО его детей:
                                        формат FDT кладёт свойства узла перед
                                        подузлами, так что к reg cpu@N ячейки
                                        уже будут прочитаны честно */
       let mut sc_cpus: u32 = 0;
   
       loop {
           let tok = be32(p, pos); pos += 4;
           match tok {
               FDT_BEGIN_NODE => {
                   depth += 1;
                   let l = unsafe { rd_cstr(p, pos, &mut namebuf) };
                   pos += (l + 4) & !3;   /* имя + NUL, выровненные на 4 */
                   if depth == 2 {
                       _n2len = if l > 63 { 63 } else { l };
                       node2[.._n2len].copy_from_slice(&namebuf[.._n2len]);
                       let n = &node2[.._n2len];
                       is_mem  = slice_starts_with(n, b"memory");
                       is_uart = slice_starts_with(n, b"uart") || slice_starts_with(n, b"pl011");
                       is_cpus = slice_starts_with(n, b"cpus");
                       /* Шаг 14д */
                       is_timer = slice_starts_with(n, b"timer");
                   } else if depth == 3 && is_cpus {
                       /* Шаг 14г: только узлы вида cpu@N — счётчик ядер.
                          Баг №23: префикс "cpu" ловил и узел cpu-map
                          (иерархия кластеров в /cpus) — лишний счёт и
                          сдвиг MPIDRS. Сверяем до разделителя @. */
                       in_cpu = slice_starts_with(&namebuf[..l], b"cpu@");
                       if in_cpu {
                           unsafe {
                               let c = core::ptr::addr_of!(CPU_COUNT).read_volatile();
                               if c < 8 {
                                   core::ptr::addr_of_mut!(CPU_COUNT).write_volatile(c + 1);
                                   cur_cpu = c;
                               } else {
                                   crate::println!("[DTB] cpu сверх каркаса парсера — не считаю");
                                   in_cpu = false;
                               }
                           }
                       }
                   }
               }
               FDT_END_NODE => {
                   depth -= 1;
                   if depth == 1 { _n2len = 0; is_mem = false; is_uart = false; is_cpus = false; is_timer = false; }
                   if depth == 2 { in_cpu = false; }   /* закрылся узел cpu@N */
               }
               FDT_PROP => {
                   let len = be32(p, pos) as usize; pos += 4;
                   let nameoff = be32(p, pos) as usize; pos += 4;
                   let voff = pos; pos += (len + 3) & !3;   /* значение + паддинг */
   
                   unsafe {
                       let namep = p.add(off_str + nameoff);
                       if depth == 1 {
                           if cstr_eq(namep, b"#interrupt-cells") {
                               let gic_interrupt_cells = be32(p.add(voff), 0);
                               InterruptCells::set(gic_interrupt_cells);
                               crate::println!("[DTB] #interrupt-cells = {}", gic_interrupt_cells);
                           }
   
                           /* свойства корня: разрядность ячеек для всех reg ниже */
                           if cstr_eq(namep, b"#address-cells") { ac = be32(p.add(voff), 0); }
                           else if cstr_eq(namep, b"#size-cells") { sc = be32(p.add(voff), 0); }
                       } else if depth == 2 {
                           /* сравниваем ИМЯ СВОЙСТВА, а не имя узла */
                           if is_mem && cstr_eq(namep, b"reg") {
                               if let Some((b, s)) = reg_cells(p.add(voff), len, ac, sc) { st_ram(b, s); }
                           }
                           if is_uart && cstr_eq(namep, b"reg") {
                               if let Some((b, _)) = reg_cells(p.add(voff), len, ac, sc) { st_uart(b); }
                           }
                           if cstr_eq(namep, b"compatible") {
                               if contains(p.add(voff), len, b"arm,armv8-timer") { st_timer(); }
                           }
                           /* Шаг 14г: ячейки узла /cpus — свои, не корневые */
                           if is_cpus {
                               if cstr_eq(namep, b"#address-cells") { ac_cpus = be32(p.add(voff), 0); }
                               if cstr_eq(namep, b"#size-cells") { sc_cpus = be32(p.add(voff), 0); }
                           }
                           /* Шаг 14д: тройки interrupts таймера.
                              Размер ячейки — #interrupt-cells контроллера
                              (InterruptCells; дефолт 3 — стандарт GIC: type,
                              number, flags). Кросс-референс «узел A описывает
                              формат узла B» — следующий шаг: свойство живёт
                              в /intc, а не в корне; корневой read — заглушка.
                              Порядок троек — по binding arm,armv8-timer:
                              [0] secure, [1] non-secure, [2] virtual, [3] hyp.
                              Ядро живёт на non-secure физическом — тройка [1].
                              Flags пока не потребляем: для PPI GIC по умолчанию
                              level-sensitive, конфигурация QEMU выставляет верную. */
                           if is_timer && cstr_eq(namep, b"interrupts") {
                               let cell_size = InterruptCells::get() as usize * 4;
                               if len % cell_size != 0 {
                                   crate::println!("[DTB] timer: interrupts: длина {} не кратна размеру ячейки {}", len, cell_size);
                               } else {
                                   let ntrip = len / cell_size;
                                   crate::println!("[DTB] timer: найдено {} interrupt-троек (cell={})", ntrip, cell_size);
                                   for i in 0..ntrip.min(4) {
                                       let t = be32(p.add(voff), i * cell_size);
                                       let n = be32(p.add(voff), i * cell_size + 4);
                                       if i == 1 && t == 1 {
                                           st_timer_irq(n + 16);
                                       }
                                       crate::println!("[DTB] timer: irq[{}] type={} num={} (IntID {})",
                                           i, t, n, if t == 1 { n + 16 } else { n });
                                   }
                               }
                               crate::println!("[DTB] После парсинга: INTERRUPT_CELLS = {}", InterruptCells::get());
                           }
                           if is_timer && cstr_eq(namep, b"clock-frequency") {
                               if len >= 4 {
                                   st_timer_freq(be32(p.add(voff), 0));
                               }
                           }
                       } else if depth == 3 {
                           /* Шаг 14г: reg узла cpu@N → MPIDR.
                              На virt: cpu@0 → 0, cpu@1 → 1 (Aff0 = номер);
                              значение reg совпадает с MPIDR младшей ячейки. */
                           if is_cpus && in_cpu && cstr_eq(namep, b"reg") {
                               if let Some((b, _)) = reg_cells(p.add(voff), len, ac_cpus, sc_cpus) {
                                   core::ptr::addr_of_mut!(MPIDRS).write_volatile({
                                       let mut m = core::ptr::addr_of!(MPIDRS).read_volatile();
                                       m[cur_cpu] = b;
                                       m
                                   });
                               }
                           }
                       }
                   }
               }
               FDT_NOP => {}
               FDT_END => break,
               _ => {
                   crate::println!("[DTB] неизвестный токен 0x{:08x} на смещении 0x{:x} — halting", tok, pos);
                   loop { core::hint::spin_loop(); }
               }
           }
       }
   
       crate::println!("[DTB] memory: base=0x{:x} size=0x{:x} ({} MiB)", ram_base(), ram_size(), ram_size() >> 20);
       crate::println!("[DTB] uart: DTB=0x{:x} const=0x9000000", uart_base());
       unsafe {
           let t = core::ptr::addr_of!(TIMER_OK).read_volatile();
           crate::println!("[DTB] timer arm,armv8-timer: {}", if t == 1 { "found" } else { "not found" });
   
           /* Шаг 14д: что дерево сказало о таймере конкретно */
           let irq = timer_irq();
           let f = timer_freq();
           if irq != 0 {
               crate::println!("[DTB] timer: IRQ из дерева IntID={}", irq);
           }
           if f != 0 {
               crate::println!("[DTB] timer: clock-frequency={} Hz", f);
           } else {
               crate::println!("[DTB] timer: clock-frequency нет — частота из CNTFRQ_EL0");
           }
   
           /* Шаг 14г: что дерево сказало о ядрах */
           let n = core::ptr::addr_of!(CPU_COUNT).read_volatile();
           if n > 0 {
               let m = core::ptr::addr_of!(MPIDRS).read_volatile();
               crate::println!("[DTB] cpus: {} (mpidr 0..{})", n, n - 1);
               for i in 0..n.min(8) {
                   crate::println!("[DTB]   cpu{}: mpidr=0x{:x}", i, m[i]);
               }
           }
       }
   }