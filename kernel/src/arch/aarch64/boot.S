/* ============================================================
   src/arch/aarch64/boot.S — шаг 13b + 14г + 15 (8 ядер).
   Изменения против шага 14г:
     1) __cpu_stacks удалён из .bss — массив переехал в Rust
        (config.rs::CPU_STACKS, [CpuStack; NUM_CPUS]). Размер
        идёт от NUM_CPUS автоматически: поменяли константу —
        boot.S подхватит новый размер через CPU_STACK_SIZE_SYM.
        Это убирает класс багов «поменял NUM_CPUS, забыл boot.S»;
     2) smp_entry читает CPU_STACKS + CPU_STACK_SIZE_SYM
        (по той же дисциплине, что PERCPU_STRIDE_SYM);
     3) idle вторичных ядер — wfe без sevl (баг 13d: sevl
        поднимал event локально, wfe просыпался мгновенно,
        IRQ терялись; на 8 ядрах это критичнее, чем на 2).
   _start (cpu0) не меняется: стек из link.ld.
   ============================================================ */

.macro SAVE_FRAME
    sub   sp, sp, #288
    stp   x0,  x1,  [sp, #16*0]
    stp   x2,  x3,  [sp, #16*1]
    stp   x4,  x5,  [sp, #16*2]
    stp   x6,  x7,  [sp, #16*3]
    stp   x8,  x9,  [sp, #16*4]
    stp   x10, x11, [sp, #16*5]
    stp   x12, x13, [sp, #16*6]
    stp   x14, x15, [sp, #16*7]
    stp   x16, x17, [sp, #16*8]
    stp   x18, x19, [sp, #16*9]
    stp   x20, x21, [sp, #16*10]
    stp   x22, x23, [sp, #16*11]
    stp   x24, x25, [sp, #16*12]
    stp   x26, x27, [sp, #16*13]
    stp   x28, x29, [sp, #16*14]
    stp   x30, xzr, [sp, #16*15]
    mrs   x0, elr_el1
    mrs   x1, spsr_el1
    stp   x0, x1, [sp, #256]
    tbz   x1, #0, 88f       /* SPsel=0 → исключение из EL0 */
    add   x0, sp, #288      /* EL1: «исходный SP» — верх фрейма */
    b     89f
88: mrs   x0, sp_el0        /* EL0: сохранить пользовательский стек */
89: str   x0, [sp, #272]
.endm

.macro RESTORE_FRAME
    ldp   x0, x1, [sp, #256]
    msr   elr_el1, x0
    msr   spsr_el1, x1
    ldr   x2, [sp, #272]    /* исходный SP прерванного кода */
    tbnz  x1, #0, 78f       /* SPsel=1 → EL1: SP вернёт финальный add */
    msr   sp_el0, x2        /* EL0t: вернуть пользовательский стек */
    b     79f
78:
79:
    ldp   x2,  x3,  [sp, #16*1]
    ldp   x4,  x5,  [sp, #16*2]
    ldp   x6,  x7,  [sp, #16*3]
    ldp   x8,  x9,  [sp, #16*4]
    ldp   x10, x11, [sp, #16*5]
    ldp   x12, x13, [sp, #16*6]
    ldp   x14, x15, [sp, #16*7]
    ldp   x16, x17, [sp, #16*8]
    ldp   x18, x19, [sp, #16*9]
    ldp   x20, x21, [sp, #16*10]
    ldp   x22, x23, [sp, #16*11]
    ldp   x24, x25, [sp, #16*12]
    ldp   x26, x27, [sp, #16*13]
    ldp   x28, x29, [sp, #16*14]
    ldp   x30, xzr, [sp, #16*15]
    ldp   x0,  x1,  [sp, #16*0]
    add   sp, sp, #288
.endm

/* Единый каркас обработки исключения: сохранить фрейм,
   отдать диспетчеру указатель фрейма, получить обратно SP
   (диспетчер может переключить контекст), восстановить, eret. */
.macro EXCEPTION_BODY dispatcher
    SAVE_FRAME
    mov   x0, sp
    bl    \dispatcher  // Здесь будет вызываться sync_dispatch из Rust
    mov   sp, x0
    RESTORE_FRAME
    eret
.endm

.section .text.boot, "ax"
.global _start
.type _start, %function
_start:
    /* 0. Шаг 14: сохранить x0 — адрес DTB при Linux boot protocol.
       DTB_X0 объявлен в Rust с ненулевой инициализацией -> лежит
       в .data: bss-обнуление его не тронет. */
    adrp    x20, DTB_X0
    add     x20, x20, :lo12:DTB_X0
    str     x0, [x20]

    /* 1. Запретить прерывания до установки обработчиков */
    msr     daifset, #0xF

    /* 2. Per-CPU: блок ЭТОГО ядра. Бут-ядро всегда cpu0:
       PERCPU_BASE + 0*STRIDE = начало массива. */
    ldr     x1, =PERCPU_BASE
    msr     tpidr_el1, x1

    /* 3. Стек: SP на верх стековой области (link.ld, .stack) */
    ldr     x1, =__stack_top
    mov     sp, x1

    /* 4. Обнулить BSS */
    ldr     x1, =__bss_start
    ldr     x2, =__bss_end
1:  cmp     x1, x2
    b.hs    2f
    stp     xzr, xzr, [x1], #16
    b       1b
2:

    /* 5. Установить таблицу векторов EL1 */
    ldr     x1, =vectors
    msr     vbar_el1, x1

    /* 6. Инициализировать UART PL011 */
    bl      uart_init

    /* 7. Передать управление Rust-коду ядра */
    bl      kernel_main

3:  wfe
    b       3b

/* ---- Таблица векторов исключений EL1 ---- */
.section .vectors, "ax"
.balign 2048
.global vectors
vectors:
    .rept 4
    b       exception_halt
        .balign 128
    .endr
    b       sync_entry       /* 0x200 */
    .balign 128
    b       irq_entry        /* 0x280 */
    .balign 128
    b       exception_halt   /* 0x300: FIQ */
    .balign 128
    b       exception_halt   /* 0x380: SError */
    .balign 128

    b       sync_entry       /* 0x400 */
    .balign 128
    b       irq_entry        /* 0x480 */
    .balign 128
    b       exception_halt   /* 0x500: FIQ */
    .balign 128
    b       exception_halt   /* 0x580: SError */
    .balign 128

    .rept 4
        b       exception_halt
        .balign 128
    .endr

/* Аварийный стек для exception_halt */
.section .bss
.balign 16
exception_stack:
    .space 4096
exception_stack_top:

/* ---- Стеки вторичных ядер: ПЕРЕЕХАЛИ В RUST (config.rs::CPU_STACKS).
   Слот i = [CPU_STACKS + i*CPU_STACK_SIZE, ... + (i+1)*CPU_STACK_SIZE);
   верх стека cpu i = base + (i+1)*CPU_STACK_SIZE.
   Слот cpu0 не используется: бут-ядро живёт на .stack из link.ld.
   Размер идёт от NUM_CPUS автоматически через CPU_STACK_SIZE_SYM. */

/* ---- Точка входа вторичного ядра ---- */
.section .text.smp, "ax"
.global smp_entry
.type smp_entry, %function
smp_entry:
    msr     daifset, #0xF

    /* Свой per-CPU блок: Aff0 из MPIDR_EL1 — номер ядра на virt.
       x1 = PERCPU_BASE + Aff0 * PERCPU_STRIDE (значение страйда
       из Rust: PERCPU_STRIDE_SYM, грузим из .data — identity
       RAM работает и до MMU). */
    mrs     x2, mpidr_el1
    and     x2, x2, #0xff
    ldr     x1, =PERCPU_BASE
    ldr     x3, =PERCPU_STRIDE_SYM
    ldr     x3, [x3]
    madd    x1, x2, x3, x1
    msr     tpidr_el1, x1

    /* Свой стек: CPU_STACKS + (Aff0+1) * CPU_STACK_SIZE.
       CPU_STACK_SIZE_SYM — .data (ненулевая инициализация),
       bss-обнуление значение не трогает. */
    ldr     x1, =CPU_STACKS
    ldr     x3, =CPU_STACK_SIZE_SYM
    ldr     x3, [x3]
    add     x2, x2, #1
    madd    x1, x2, x3, x1
    mov     sp, x1

    ldr     x1, =vectors
    msr     vbar_el1, x1
    bl      secondary_main
1:  wfe
    b       1b

.section .text.exceptions, "ax"
.global sync_entry
.type sync_entry, %function
sync_entry:
    EXCEPTION_BODY sync_dispatch  // Изменили имя на sync_dispatch_asm

.global irq_entry
.type irq_entry, %function
irq_entry:
    EXCEPTION_BODY irq_dispatch

.global exception_halt
exception_halt:
    ldr     x9, =exception_stack_top
    mov     sp, x9
    stp     x0, x1, [sp, #-16]!
    stp     x2, x3, [sp, #-16]!
    mrs     x0, esr_el1
    mrs     x1, far_el1
    mrs     x2, elr_el1
    bl      report_exception
5:  wfe
    b       5b