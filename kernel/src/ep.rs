/* ===== Шаг 21b: реестр endpoint'ов =====
 * Мина из run65: endpoint алиасился с task id — супервизор, попав
 * в слот 3, ел поток консоли. Реестр разрывает связь: endpoint →
 * task id живёт в таблице ядра; владение назначается в единственной
 * точке (грант владельца), рестарт переассайнит.
 * ABI сохранён: EP_B=1, EP_CONSOLE=3 — user-блобы не пересобираются.
 * Очередь по-прежнему принадлежит задаче; меняется только резолвинг
 * адресата в send. Отсутствие endpoint в реестре = BadEndpoint
 * (существующая семантика отказа, отказ не фатален). */

 use core::sync::atomic::{AtomicUsize, Ordering};

 pub const NUM_EP: usize = 16;
 pub const EP_INVALID: usize = usize::MAX;
 
 /* ABI endpoint'ов — совпадает с константами, зашитыми в user-блобах.
    Менять только вместе с пересборкой всех блобов. */
 pub const EP_B:       usize = 1;
 pub const EP_CONSOLE: usize = 3;
 
 /* Реестр: без общего замка — каждая ячейка атомарна, операции редкие
    и однословные. register — compare_exchange (два владельца одного
    endpoint невозможны), reassign — безусловный store (путь рестарта). */
 static REGISTRY: [AtomicUsize; NUM_EP] =
     [const { AtomicUsize::new(EP_INVALID) }; NUM_EP];

pub const EP_RAMFS: usize = 4;   // ramfs v1: endpoint файлового сервиса
 
/// Первичная регистрация владельца. false — endpoint уже занят другой задачей.
/// API «первого занятия» в паре к reassign (путь рестарта). Пока владельцев
/// назначает ядро фиксированно (main.rs), дублей нет и register не дёргается;
/// станет живым при динамической выдаче endpoint'ов через гранты.
#[allow(dead_code)]
 pub fn register(ep: usize, task: usize) -> bool {
     if ep >= NUM_EP { return false; }
     match REGISTRY[ep].compare_exchange(
         EP_INVALID, task, Ordering::AcqRel, Ordering::Acquire)
     {
         Ok(_) => true,
         Err(cur) if cur == task => true,   // повторная регистрация себя — ок
         Err(_) => false,
     }
 }
 

 pub fn reassign(ep: usize, task: usize) {
     if ep < NUM_EP {
         REGISTRY[ep].store(task, Ordering::Release);
     }
 }
 
 /// Резолвинг: endpoint → task id.
 pub fn lookup(ep: usize) -> Option<usize> {
     if ep >= NUM_EP { return None; }
     match REGISTRY[ep].load(Ordering::Acquire) {
         EP_INVALID => None,
         t => Some(t),
     }
 }
 
 /// Диагностика: отпечаток реестра (для лога инициализации).
 pub fn dump() {
     crate::println!("[EP] реестр:");
     for ep in 0..NUM_EP {
         let t = REGISTRY[ep].load(Ordering::Acquire);
         if t != EP_INVALID {
             crate::println!("  ep {} -> task {}", ep, t);
         }
     }
 }