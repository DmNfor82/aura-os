/* src/arch/aarch64/link.ld */
ENTRY(_start)

SECTIONS
{
    /* QEMU virt: ядро с 0x40200000 — 2 МБ зазор от базы RAM под DTB.
       QEMU генерирует дерево с totalsize ~1 МБ (дамп virt.dtb — тому
       свидетель): зазор обязан быть не меньше, иначе arm_load_dtb
       молча пропустит загрузку (лимит = начало ELF-образа). */
    . = 0x40200000;

    /* Стартовый код обязан быть в самом начале образа */
    .text.boot : ALIGN(2048) {
        KEEP(*(.text.boot))
    }

    /* Таблица векторов: база должна быть выровнена на 2048 байт,
       каждый слот — 128 байт */
    .vectors : ALIGN(2048) {
        KEEP(*(.vectors))
    }

    .text : {
        *(.text .text.*)
    }

    .rodata : ALIGN(8) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(8) {
        *(.data .data.*)
    }

    /* BSS: обнуляется ассемблером до входа в Rust */
    .bss (NOLOAD) : ALIGN(8) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(8);
        __bss_end = .;
    }

    /* Ядерный стек: 64 КБ — с запасом для ядра и обработчиков исключений.
       NOLOAD: секция не попадает в файл, только в адресное пространство. */
    .stack (NOLOAD) : ALIGN(16) {
        . += 64K;
        __stack_top = .;
    }

    /* Конец образа ядра: за этой границей PMM (шаг 9) может раздавать
       физическую память. Всё ниже — ядро: код, данные, bss, стеки,
       таблицы MMU. Символ используется из Rust: extern "C" static _end. */
    PROVIDE(_end = .);

    /DISCARD/ : { *(.comment) *(.eh_frame) *(.note*) *(.gnu*) }
}