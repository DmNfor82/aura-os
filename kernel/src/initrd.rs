/* ===== src/initrd.rs — шаги 22b, 23b =====
 * Приём initrd от QEMU. Каскад из двух путей:
 * 1) свойства linux,initrd-start/end в /chosen (штатный путь);
 * 2) скан верхнего окна RAM (32 МиБ, границы — из дерева).
 * Формат ARDF см. tools/mkinitrd.py: заголовок 16 байт, записи по 48.
 * Шаг 23b: запись "manifest" — таблица запуска (name, cpu, flags).
 */

 static mut SAVED: Option<Image> = None;

 #[derive(Clone, Copy)]
 pub struct Image { pub base_pa: u64, pub size: usize }
 
 const DTB_BASE: u64 = 0x4000_0000;
 const ARDF_MAGIC_BE: u32 = 0x41524446; // "ARDF" при big-endian чтении байтов
 
 unsafe fn rd32be(p: *const u8, off: usize) -> u32 {
     ((*p.add(off) as u32) << 24) | ((*p.add(off + 1) as u32) << 16)
         | ((*p.add(off + 2) as u32) << 8) | (*p.add(off + 3) as u32)
 }
 unsafe fn rd64be(p: *const u8, off: usize) -> u64 {
     ((rd32be(p, off) as u64) << 32) | rd32be(p, off + 4) as u64
 }
 unsafe fn rd32le(p: *const u8, off: usize) -> u32 {
     (*p.add(off) as u32) | ((*p.add(off + 1) as u32) << 8)
         | ((*p.add(off + 2) as u32) << 16) | ((*p.add(off + 3) as u32) << 24)
 }
 unsafe fn cstr_eq(p: *const u8, s: &[u8]) -> bool {
     for (i, b) in s.iter().enumerate() {
         if *p.add(i) != *b { return false; }
     }
     *p.add(s.len()) == 0
 }
 
 pub fn store(img: Image) {
     unsafe { SAVED = Some(img); }
 }
 
 pub fn get() -> Option<Image> {
     unsafe { SAVED }
 }
 
 /// Путь 1: ищем initrd в /chosen DTB.
 fn from_chosen() -> Option<Image> {
     unsafe {
         let dtb = DTB_BASE as *const u8;
         if rd32be(dtb, 0) != 0xd00d_feed { return None; }
         let off_struct = rd32be(dtb, 8) as usize;
         let off_strings = rd32be(dtb, 12) as usize;
 
         let mut p = off_struct;
         let mut depth = 0usize;
         let mut in_chosen = false;
         let (mut start, mut end): (u64, u64) = (0, 0);
 
         loop {
             let tok = rd32be(dtb, p);
             p += 4;
             match tok {
                 1 => { // BEGIN_NODE
                     let mut name_end = p;
                     while *dtb.add(name_end) != 0 { name_end += 1; }
                     if depth == 1
                         && name_end - p == 6
                         && *dtb.add(p) == b'c' && *dtb.add(p + 1) == b'h'
                         && *dtb.add(p + 2) == b'o' && *dtb.add(p + 3) == b's'
                         && *dtb.add(p + 4) == b'e' && *dtb.add(p + 5) == b'n'
                     { in_chosen = true; }
                     depth += 1;
                     p = (name_end + 1 + 3) & !3;
                 }
                 2 => { // END_NODE
                     depth -= 1;
                     if depth <= 1 { in_chosen = false; }
                 }
                 3 => { // PROP
                     let len = rd32be(dtb, p) as usize;
                     let nameoff = rd32be(dtb, p + 4) as usize;
                     let voff = p + 8;
                     if in_chosen && len == 8 {
                         let np = dtb.add(off_strings + nameoff);
                         if cstr_eq(np, b"linux,initrd-start") { start = rd64be(dtb, voff); }
                         if cstr_eq(np, b"linux,initrd-end")   { end   = rd64be(dtb, voff); }
                     }
                     p = voff + ((len + 3) & !3);
                 }
                 4 => {}       // NOP
                 9 => break,   // END
                 _ => break,   // мусор — выходим безопасно
             }
         }
         if start != 0 && end > start {
             Some(Image { base_pa: start, size: (end - start) as usize })
         } else {
             None
         }
     }
 }
 
/// Путь 2: скан верхнего окна RAM (32 МиБ) в поисках ARDF-образа.
/// Границы RAM берём из дерева — dtb::init() к этому моменту отработал
/// (detect() вызывается в kernel_main после PMM init и assert'ов RAM).
/// Ограничение: run-протокол кладёт образ -device loader на 0x46000000.
/// При -m 128M это ровно верхнее окно; если RAM меняется, адрес loader'а
/// в команде обязан оставаться внутри окна (или расширить WINDOW).
/// Штатный путь — /chosen (-initrd): тогда скан вообще не выполняется.
fn scan() -> Option<Image> {
    let base = crate::dtb::ram_base();
    let top  = base + crate::dtb::ram_size();
    if base == 0 || top <= base { return None; }
    const WINDOW: u64 = 32 * 1024 * 1024;
    let lo = if top - base > WINDOW { top - WINDOW } else { base };
    unsafe {
        let mut pa = lo;
        while pa < top {
            let p = pa as *const u8;
            if *p == b'A' && *p.add(1) == b'R'
                && *p.add(2) == b'D' && *p.add(3) == b'F'
            {
                let ver   = rd32le(p, 4);
                let count = rd32le(p, 8) as usize;
                if ver == 1 && count >= 1 && count <= 64 {
                    let mut end_max: u64 = 0;
                    let mut ok = true;
                    for i in 0..count {
                        let off = rd32le(p, 16 + i * 48 + 32) as u64;
                        let sz  = rd32le(p, 16 + i * 48 + 36) as u64;
                        if off < 16 || off + sz > (top - pa) { ok = false; break; }
                        if off + sz > end_max { end_max = off + sz; }
                    }
                    if ok && end_max > 0 {
                        let size = (end_max + 4095) & !4095;
                        return Some(Image { base_pa: pa, size: size as usize });
                    }
                }
            }
            pa += 4;
        }
        None
    }
}
 
 /// Точка входа: /chosen, затем скан.
 pub fn detect() -> Option<Image> {
     if let Some(img) = from_chosen() {
         return Some(img);
     }
     scan()
 }
 
 /// Поиск записи ARDF по имени: возвращает (PA данных, размер) или None.
 pub fn blob(img: &Image, name: &[u8]) -> Option<(u64, usize)> {
     unsafe {
         let base = img.base_pa as *const u8;
         if rd32be(base, 0) != ARDF_MAGIC_BE { return None; }
         let count = rd32le(base, 8) as usize;
         for i in 0..count {
             let rec = base.add(16 + i * 48);
             let mut n = 0usize;
             while n < 32 && *rec.add(n) != 0 { n += 1; }
             if n == name.len()
                 && (0..n).all(|j| *rec.add(j) == name[j])
             {
                 let off = rd32le(rec, 32) as u64;
                 let sz  = rd32le(rec, 36) as usize;
                 return Some((img.base_pa + off, sz));
             }
         }
         None
     }
 }
 
 /* Срез данных записи: PA → &[u8]. Ядро видит RAM напрямую,
     так что достаточно обернуть физический адрес в ссылку. */
 pub fn blob_slice(img: &Image, name: &[u8]) -> Option<&'static [u8]> {
     blob(img, name).map(|(pa, sz)| unsafe {
         core::slice::from_raw_parts(pa as *const u8, sz)
     })
 }
 

/* ===== Шаг 23b: манифест запуска =====
 * Формат упаковщика: записи ПО 48 БАЙТ — name[32] (смещ. 0),
 * cpu:u32le (32), flags:u32le (36), добивка (40..48).
 * Бит 0 флагов = ROLE_SUP. Порядок записей = порядок спавна.
 *
 * БАГ run65: без явной добивки Rust давал size_of::<ManEntry>() == 40 —
 * шаг среза 40 при 48 в файле: первая запись читалась верно, вторая
 * попадала на нули, третья — на байт cpu (0x02, невидим в логе),
 * четвёртая теряла бит ROLE_SUP. Проверка ниже делает ошибку невозможной. */

 pub const MAN_ROLE_SUP: u32 = 1 << 0;
 pub const MAN_ENTRY_SIZE: usize = 48;
 
 #[repr(C)]
 #[derive(Clone, Copy)]
 pub struct ManEntry {
     pub name:  [u8; 32],
     pub cpu:   u32,      // смещение 32 — как пишет упаковщик
     pub flags: u32,      // смещение 36
     pub _pad:  [u8; 8],  // 40..48 — добивка до размера записи файла
 }
 const _: () = assert!(core::mem::size_of::<ManEntry>() == MAN_ENTRY_SIZE);
 
 /// Манифест как срез записей. None — записи нет (старый образ).
 pub fn manifest(img: &Image) -> Option<&'static [ManEntry]> {
     let (pa, sz) = blob(img, b"manifest")?;
     if sz == 0 || sz % MAN_ENTRY_SIZE != 0 || pa % 4 != 0 {
         return None;
     }
     Some(unsafe {
         core::slice::from_raw_parts(pa as *const ManEntry, sz / MAN_ENTRY_SIZE)
     })
 }
 
 /// Имя записи манифеста — до первого NUL.
 pub fn entry_name(e: &ManEntry) -> &[u8] {
     let n = e.name.iter().position(|&b| b == 0).unwrap_or(32);
     &e.name[..n]
 }

 /* ===== Шаг 23c: гранты как данные =====
 * Запись "grants" в ARDF: записи по 64 байта —
 * name[32], kind:u32le (32), slot:u32le (36), rights:u32le (40),
 * a:u32le (44), b:u32le (48), добивка (52..64).
 * kind — абстрактный код формата, маппинг в константы caps в grant_apply();
 * rights: 1 = RIGHT_EXEC (единственное используемое значение).
 * a/b: SEND — endpoint; MMIO — PA и размер; IRQ — IntID; иначе 0.
 * 64, а не 48: PA+размер MMIO не влезают в 48 при имени в 32 байта.
 * BUILTIN_GRANTS — каскадный fallback для старых образов; состав обязан
 * совпадать с GRANTS в tools/mkinitrd.py (проверка — поведением run67). */

pub const MAN_KIND_SEND: u32 = 1;
pub const MAN_KIND_MMIO: u32 = 2;
pub const MAN_KIND_RECV: u32 = 3;
pub const MAN_KIND_SUP:  u32 = 4;
pub const MAN_KIND_IRQ: u32 = 5;   // шаг 22: a = IntID
pub const MAN_RIGHT_EXEC: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GrantEntry {
    pub name:   [u8; 32],
    pub kind:   u32,   // 32
    pub slot:   u32,   // 36 — слот капы (ABI, виден user-коду)
    pub rights: u32,   // 40
    pub a:      u32,   // 44 — SEND: endpoint; MMIO: PA
    pub b:      u32,   // 48 — MMIO: размер
    pub _pad:   [u8; 12], // 52..64
}
const _: () = assert!(core::mem::size_of::<GrantEntry>() == 64);

/// Имя как [u8;32] с NUL-добивкой — для const-конструирования.
pub const fn man_name(s: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < s.len() && i < 31 {
        out[i] = s[i];
        i += 1;
    }
    out
}

pub static BUILTIN_GRANTS: [GrantEntry; 17] = [
    // u: slot 0 — SEND на endpoint 3 (console; EP_CONSOLE в main.rs = 3)
    GrantEntry { name: man_name(b"u"), kind: MAN_KIND_SEND, slot: 0,
                 rights: MAN_RIGHT_EXEC, a: 3, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"console"), kind: MAN_KIND_RECV, slot: 0,
                 rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    // console: slot 1 — MMIO UART (PA/размер — те же, что в check_mmio в main.rs)
    GrantEntry { name: man_name(b"console"), kind: MAN_KIND_MMIO, slot: 1,
                 rights: MAN_RIGHT_EXEC, a: 0x0900_0000, b: 0x1000, _pad: [0; 12] },
    GrantEntry { name: man_name(b"sup"), kind: MAN_KIND_RECV, slot: 0,
                 rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"sup"), kind: MAN_KIND_SUP, slot: 1,
                 rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    // Шаг 22: драйвер virq — recv-очередь, MMIO UART, IRQ IntID 33.
    GrantEntry { name: man_name(b"virq"), kind: MAN_KIND_RECV, slot: 0,
        rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"virq"), kind: MAN_KIND_MMIO, slot: 1,
        rights: MAN_RIGHT_EXEC, a: 0x0900_0000, b: 0x1000, _pad: [0; 12] },
    GrantEntry { name: man_name(b"virq"), kind: MAN_KIND_IRQ, slot: 2,
        rights: MAN_RIGHT_EXEC, a: 33, b: 0, _pad: [0; 12] },
    // Шаг 26: драйвер vrtc — recv-очередь, MMIO RTC (PL031), IRQ IntID 34,
    // плюс маппинг UART (slot 3) для печати события (лампа 'T').
    GrantEntry { name: man_name(b"vrtc"), kind: MAN_KIND_RECV, slot: 0,
        rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"vrtc"), kind: MAN_KIND_MMIO, slot: 1,
        rights: MAN_RIGHT_EXEC, a: 0x0901_0000, b: 0x1000, _pad: [0; 12] },
    GrantEntry { name: man_name(b"vrtc"), kind: MAN_KIND_IRQ, slot: 2,
        rights: MAN_RIGHT_EXEC, a: 34, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"vrtc"), kind: MAN_KIND_MMIO, slot: 3,
        rights: MAN_RIGHT_EXEC, a: 0x0900_0000, b: 0x1000, _pad: [0; 12] },
    // Шаг 28: ramfs — RECV-очередь и SEND на console (ответы, EP_CONSOLE=3);
    // console — SEND на ramfs (запросы, EP_RAMFS=4). CAP_PAGE в манифесте нет:
    // PA общей страницы динамический, грантует код спавна (user.rs).
    GrantEntry { name: man_name(b"ramfs"), kind: MAN_KIND_RECV, slot: 0,
        rights: MAN_RIGHT_EXEC, a: 0, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"ramfs"), kind: MAN_KIND_SEND, slot: 1,
        rights: MAN_RIGHT_EXEC, a: 3, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"console"), kind: MAN_KIND_SEND, slot: 2,
        rights: MAN_RIGHT_EXEC, a: 4, b: 0, _pad: [0; 12] },
    // Шаг 30: intruder — SEND на ep 4 (ramfs) и MMIO UART (слот 1) для лампы R.
    GrantEntry { name: man_name(b"intruder"), kind: MAN_KIND_SEND, slot: 0,
        rights: MAN_RIGHT_EXEC, a: 4, b: 0, _pad: [0; 12] },
    GrantEntry { name: man_name(b"intruder"), kind: MAN_KIND_MMIO, slot: 1,
        rights: MAN_RIGHT_EXEC, a: 0x0900_0000, b: 0x1000, _pad: [0; 12] },
];

pub fn grants(img: &Image) -> Option<&'static [GrantEntry]> {
    let (pa, sz) = blob(img, b"grants")?;
    if sz == 0 || sz % 64 != 0 || pa % 4 != 0 {
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(pa as *const GrantEntry, sz / 64) })
}

pub fn grant_name(e: &GrantEntry) -> &[u8] {
    let n = e.name.iter().position(|&b| b == 0).unwrap_or(32);
    &e.name[..n]
}

/// Применение гранта. false — неизвестный kind или права.
pub fn grant_apply(e: &GrantEntry, t: usize) -> bool {
    if e.rights != MAN_RIGHT_EXEC { return false; }
    match e.kind {
        MAN_KIND_SEND => {
            crate::caps::grant_send(t, e.slot as usize, e.a as usize);
        }
        MAN_KIND_MMIO => {
            crate::caps::grant_resource(t, e.slot as usize, crate::caps::CAP_MMIO,
                crate::caps::RIGHT_EXEC, e.a as u64, e.b as u64);
        }
        MAN_KIND_RECV => {
            crate::caps::grant(t, e.slot as usize, crate::caps::CAP_RECV,
                crate::caps::RIGHT_EXEC);
        }
        MAN_KIND_SUP => {
            crate::caps::grant(t, e.slot as usize, crate::caps::CAP_SUP,
                crate::caps::RIGHT_EXEC);
        }
        MAN_KIND_IRQ => {
            // Шаг 22: капа и маршрут — два разных события. Капа даёт право
            // ЗНАТЬ IntID (svc#8), маршрутизация событий — IRQ_OWNERS в
            // irq.rs. Токен без маршрута — не дыра: событие без владельца
            // уходит в unknown. Отказ регистрации не валит грант: чинится
            // рестартом драйвера (re-register того же task пропускается
            // compare_exchange'ом в register_owner). e.b — резерв
            // (affinity будущих GICv3 маршрутов).
            crate::caps::grant_resource(t, e.slot as usize, crate::caps::CAP_IRQ,
                crate::caps::RIGHT_EXEC, e.a as u64, 0);
            if crate::arch::aarch64::irq::register_owner(e.a, t) {
                crate::println!("[GRANT] CAP_IRQ: task {} → IntID {} (из манифеста)", t, e.a);
            } else {
                crate::println!("[GRANT] IRQ IntID={} — маршрут не привязан (занят или < 32)", e.a);
            }
        }
        _ => return false,
    }
    true
}