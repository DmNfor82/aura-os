/* ============================================================
   src/elf.rs — шаг 21a: минимальный загрузчик ELF64 для
   user-программ из user-elf/. Читает заголовки из образа,
   проверяет PT_LOAD и постраничность, копирует сегмент в фрейм.
   Ограничение: один PT_LOAD на образ (для всех четырёх программ
   это так — data/bss пустые, GNU_STACK игнорируем).
   ============================================================ */
   use crate::println;

   const PT_LOAD: u32 = 1;
   const EM_AARCH64: u16 = 183;
   
   fn u16_at(b: &[u8], off: usize) -> u16 {
       u16::from_le_bytes([b[off], b[off + 1]])
   }
   fn u32_at(b: &[u8], off: usize) -> u32 {
       u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
   }
   fn u64_at(b: &[u8], off: usize) -> u64 {
       let mut t = [0u8; 8];
       t.copy_from_slice(&b[off..off + 8]);
       u64::from_le_bytes(t)
   }
   
   /// Диагностика образа. Возвращает e_entry. Образы статические
   /// (include_bytes!), любая ошибка здесь — сломанный билд, а не
   /// runtime-проблема, поэтому паникуем с внятным именем образа.
   pub fn check(image: &[u8], what: &str) -> u64 {
       assert!(image.len() >= 64, "{}: короткий ELF", what);
       assert!(&image[0..4] == b"\x7fELF", "{}: нет ELF-magic", what);
       assert_eq!(image[4], 2, "{}: не ELF64", what);
       assert_eq!(image[5], 1, "{}: не little-endian", what);
       assert_eq!(u16_at(image, 18), EM_AARCH64, "{}: не AArch64", what);
       let entry = u64_at(image, 24);
       println!("[ELF] {}: magic ok, entry {:#x}, {} байт", what, entry, image.len());
       entry
   }
   
   /// Шаг 21a: копирует первый PT_LOAD-сегмент образа в фрейм PA.
   /// Возвращает p_memsz (размещённые байты). Проверяет требование
   /// загрузчика: p_offset и p_vaddr кратны странице, сегмент влезает
   /// в одну страницу.
   pub fn copy_load_segment(image: &[u8], what: &str, frame: usize) -> usize {
       let phoff = u64_at(image, 32) as usize;
       let phentsize = u16_at(image, 54) as usize;
       let phnum = u16_at(image, 56) as usize;
       assert!(phentsize == 56, "{}: phentsize != 56", what);
       assert!(phoff + phnum * phentsize <= image.len(), "{}: phdrs за пределами файла", what);
   
       for i in 0..phnum {
           let ph = phoff + i * phentsize;
           if u32_at(image, ph) != PT_LOAD {
               continue;
           }
           let p_offset = u64_at(image, ph + 8) as usize;
           let p_vaddr  = u64_at(image, ph + 16) as usize;
           let p_filesz = u64_at(image, ph + 32) as usize;
           let p_memsz  = u64_at(image, ph + 40) as usize;
   
           assert!(p_offset % 0x1000 == 0, "{}: p_offset {:#x} не кратен 0x1000", what, p_offset);
           assert!(p_vaddr % 0x1000 == 0, "{}: p_vaddr {:#x} не кратен 0x1000", what, p_vaddr);
           assert!(p_filesz <= 0x1000, "{}: сегмент {} байт > страницы", what, p_filesz);
           assert!(p_memsz >= p_filesz, "{}: p_memsz < p_filesz", what);
   
           let src = &image[p_offset..p_offset + p_filesz];
           unsafe {
               let dst = frame as *mut u8;
               core::ptr::copy_nonoverlapping(src.as_ptr(), dst, p_filesz);
               if p_memsz > p_filesz {
                   core::ptr::write_bytes(dst.add(p_filesz), 0, p_memsz - p_filesz);
               }
           }
           println!("[ELF] {}: PT_LOAD off={:#x} va={:#x} filesz={} memsz={}",
                    what, p_offset, p_vaddr, p_filesz, p_memsz);
           return p_memsz;
       }
       panic!("{}: PT_LOAD не найден", what);
   }