#!/usr/bin/env python3
"""mkinitrd — пакует user-programs/user-elf/* в ramdisk-образ для aura-core.

Шаг 22a: ARDF — заголовок 16 байт + записи по 48 байт
(name[32], offset:u32le, size:u32le) + данные с выравниванием 4.
Шаг 23b: запись "manifest" — таблица запуска по 48 байт
(name[32], cpu:u32le, flags:u32le; бит 0 = ROLE_SUP).
Шаг 23c: запись "grants" — таблица грантов по 64 байта
(name[32], kind:u32le, slot:u32le, rights:u32le, a:u32le, b:u32le).
  kind — абстрактные коды формата (маппинг в ядре, src/initrd.rs);
  rights: 1 = EXEC; a/b: SEND — endpoint, MMIO — PA и размер, IRQ — IntID.
Шаг 26: vrtc — PL031 RTC (MMIO 0x09010000, IntID 34) + маппинг UART.
Шаг 27: ta (производитель, SEND ep1/ep3) и tb (потребитель,
RECV + SEND ep3) — в user-space; ядерных задач A/B больше нет.
Порядок записей манифеста = порядок спавна. Старое ядро новые записи
игнорирует; новое ядро со старым образом уходит на builtin-каскад.
"""
import struct, sys, pathlib

MAGIC        = b"ARDF"
ENTRY        = 48
GRANT_RECORD = 64
ALIGN        = 4

KIND_SEND, KIND_MMIO, KIND_RECV, KIND_SUP, KIND_IRQ = 1, 2, 3, 4, 5
RIGHT_EXEC = 1
EP_B       = 1          # ABI, общий с user-кодом
EP_CONSOLE = 3          # ABI, общий с user-кодом
EP_RAMFS = 4

UART_PA, UART_SIZE = 0x09000000, 0x1000
RTC_PA,  RTC_SIZE  = 0x09010000, 0x1000   # PL031 RTC в QEMU virt, SPI 2 → IntID 34

# Порядок = порядок спавна. flags: бит 0 — ROLE_SUP.
MANIFEST = [
    ("u",       0, 0),
    ("ramfs",   4, 0),
    ("console", 2, 0),
    ("m",       1, 0),
    ("sup",     0, 1),
    ("virq",    2, 0),
    ("vrtc",    3, 0),        # шаг 26: второй драйвер — на отдельном ядре
    ("ta",      0, 0),        # шаг 27: производитель — в user-space
    ("tb",      1, 0),        # шаг 27: потребитель — в user-space

    ("intruder", 5, 0),  # запуск на 5-м ядре   
]

# Гранты: (имя, kind, slot, rights, a, b). Состав сверять с BUILTIN_GRANTS в ядре.
GRANTS = [
    ("u",       KIND_SEND, 0, RIGHT_EXEC, EP_CONSOLE, 0),   # slot 0 → endpoint 3
    ("console", KIND_RECV, 0, RIGHT_EXEC, 0, 0),
    ("console", KIND_MMIO, 1, RIGHT_EXEC, UART_PA, UART_SIZE),
    ("sup",     KIND_RECV, 0, RIGHT_EXEC, 0, 0),
    ("sup",     KIND_SUP,  1, RIGHT_EXEC, 0, 0),
    # Шаг 22: драйвер virq — recv-очередь, MMIO UART, IRQ IntID 33.
    ("virq",    KIND_RECV, 0, RIGHT_EXEC, 0, 0),
    ("virq",    KIND_MMIO, 1, RIGHT_EXEC, UART_PA, UART_SIZE),
    ("virq",    KIND_IRQ,  2, RIGHT_EXEC, 33, 0),
    # Шаг 26: драйвер vrtc — recv-очередь, MMIO RTC, IRQ IntID 34,
    # плюс маппинг UART (слот 3) — печать события (лампа).
    ("vrtc",    KIND_RECV, 0, RIGHT_EXEC, 0, 0),
    ("vrtc",    KIND_MMIO, 1, RIGHT_EXEC, RTC_PA, RTC_SIZE),
    ("vrtc",    KIND_IRQ,  2, RIGHT_EXEC, 34, 0),
    ("vrtc",    KIND_MMIO, 3, RIGHT_EXEC, UART_PA, UART_SIZE),
    # Шаг 27: ta — SEND на B (ep 1) и на console (ep 3);
    # tb — RECV-очередь и SEND на console (ep 3).
    ("ta",      KIND_SEND, 0, RIGHT_EXEC, EP_B,       0),
    ("ta",      KIND_SEND, 3, RIGHT_EXEC, EP_CONSOLE, 0),
    ("tb",      KIND_RECV, 1, RIGHT_EXEC, 0,          0),
    ("tb",      KIND_SEND, 3, RIGHT_EXEC, EP_CONSOLE, 0),
    #
    ("ramfs",   KIND_RECV, 0, RIGHT_EXEC, 0,          0),
    ("ramfs",   KIND_SEND, 1, RIGHT_EXEC, EP_CONSOLE, 0),
    ("console", KIND_SEND, 2, RIGHT_EXEC, EP_RAMFS,   0),   # EP_RAMFS = 4
    #
    ("intruder", KIND_SEND, 0, RIGHT_EXEC, EP_RAMFS, 0),   # slot 0 → ep 4, шаг 30
    ("intruder", KIND_MMIO, 1, RIGHT_EXEC, UART_PA, UART_SIZE),  # UART для лампы R
]

def build_manifest(present):
    out = bytearray()
    for name, cpu, flags in MANIFEST:
        if name not in present:
            continue
        nm = name.encode("ascii")[:31]
        rec = bytearray(ENTRY)
        rec[0:len(nm)] = nm
        struct.pack_into("<I", rec, 32, cpu)
        struct.pack_into("<I", rec, 36, flags)
        out += rec
    return bytes(out)

def build_grants(present):
    out = bytearray()
    for name, kind, slot, rights, a, b in GRANTS:
        if name not in present:
            continue
        nm = name.encode("ascii")[:31]
        rec = bytearray(GRANT_RECORD)
        rec[0:len(nm)] = nm
        struct.pack_into("<5I", rec, 32, kind, slot, rights, a, b)
        out += rec
    return bytes(out)

def pack(out_path, inputs):
    present = {p.stem for p in inputs}
    man = build_manifest(present)
    grants = build_grants(present)
    has_man, has_gr = len(man) > 0, len(grants) > 0
    n_records = len(inputs) + (1 if has_man else 0) + (1 if has_gr else 0)

    header_size = 16 + ENTRY * n_records
    blobs = []
    cursor = (header_size + ALIGN - 1) // ALIGN * ALIGN
    for p in inputs:
        data = p.read_bytes()
        blobs.append((p.stem, cursor, data))
        cursor += len(data)
        cursor = (cursor + ALIGN - 1) // ALIGN * ALIGN
    man_off = cursor if has_man else 0
    if has_man:
        cursor += len(man)
        cursor = (cursor + ALIGN - 1) // ALIGN * ALIGN
    grants_off = cursor if has_gr else 0
    total = cursor + len(grants)

    out = bytearray(total)
    out[0:4] = MAGIC
    struct.pack_into("<I", out, 4, 1)
    struct.pack_into("<I", out, 8, n_records)
    struct.pack_into("<I", out, 12, 0)
    for i, (name, off, data) in enumerate(blobs):
        rec = 16 + i * ENTRY
        nm = name.encode("ascii")[:31]
        out[rec:rec+len(nm)] = nm
        struct.pack_into("<I", out, rec + 32, off)
        struct.pack_into("<I", out, rec + 36, len(data))
        out[off:off+len(data)] = data
    idx = len(blobs)
    if has_man:
        rec = 16 + idx * ENTRY
        nm = b"manifest"
        out[rec:rec+len(nm)] = nm
        struct.pack_into("<I", out, rec + 32, man_off)
        struct.pack_into("<I", out, rec + 36, len(man))
        out[man_off:man_off+len(man)] = man
        idx += 1
    if has_gr:
        rec = 16 + idx * ENTRY
        nm = b"grants"
        out[rec:rec+len(nm)] = nm
        struct.pack_into("<I", out, rec + 32, grants_off)
        struct.pack_into("<I", out, rec + 36, len(grants))
        out[grants_off:grants_off+len(grants)] = grants
    out_path.write_bytes(out)
    for name, off, data in blobs:
        print(f"  {name:10} off=0x{off:06x} size={len(data)}")
    if has_man:
        print(f"  manifest   off=0x{man_off:06x} size={len(man)} ({len(man)//ENTRY} записей)")
    if has_gr:
        print(f"  grants     off=0x{grants_off:06x} size={len(grants)} ({len(grants)//GRANT_RECORD} грантов)")

if __name__ == "__main__":
    out = pathlib.Path(sys.argv[1])
    ins = [pathlib.Path(a) for a in sys.argv[2:]]
    if not ins:
        sys.exit("usage: mkinitrd.py out.img file1 [file2 ...]")
    print(f"mkinitrd: {out}, {len(ins)} записей + манифест + гранты")
    pack(out, ins)