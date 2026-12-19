/* user.ld — общий скрипт для user-программ крейта aura-user.
   База 0x200000000 — слот L1[8] user-окна (как у ручных блобов).
   Всё постранично: загрузчик шага 21a требует p_vaddr и p_offset,
   кратные 0x1000.

   Стек ЗДЕСЬ НЕ РАЗМЕЩАЕТСЯ: он по-прежнему выделяется из PMM и
   мапится ядром на USER_STACK_TOP_VA (сохранение семантики run50).
   В ELF попадают только text/rodata/data/bss-сегменты программы. */
ENTRY(_start)

SECTIONS
{
    . = 0x200000000;

    .text : ALIGN(0x1000) {
        *(.text .text.*)
    }

    .rodata : ALIGN(0x1000) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(0x1000) {
        *(.data .data.*)
    }

    .bss (NOLOAD) : ALIGN(0x1000) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(0x1000);
        __bss_end = .;
    }

    /DISCARD/ : { *(.comment) *(.eh_frame) *(.note*) *(.gnu*) }
}
