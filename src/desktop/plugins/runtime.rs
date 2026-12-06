//! Runs a package's `main` module: WebAssembly, interpreted by `wasmi` with nothing but the
//! `juniper` host calls below (docs/plugins.md, "Events and logic"). The module gets no WASI:
//! no files, randomness or environment, the time only from `now`, and the network only through
//! `http` with the `network` permission. Each event has a fuel budget, memory is
//! capped, and every call goes through [`Context`], which checks the package's permissions.
//!
//! ABI, version 1. The module exports `memory`, `juniper_alloc(len: i32) -> i32` (a buffer of
//! `len` bytes the host writes the event into) and `juniper_event(ptr: i32, len: i32) -> i32`
//! (handles one JSON event, returns 0, or anything else to stop the package). Host calls take
//! UTF-8 strings as pointer and length and return 0, or -1 when the call was refused; the reason
//! goes to the package's log.

use super::{Context, Logic};
#[cfg_attr(not(feature = "blitz-ui"), allow(unused_imports))]
use crate::i18n::{t, tf};
use serde_json::Value;

/// Instructions (roughly) an event may take: about a few milliseconds of interpretation.
pub(super) const FUEL: u64 = 20_000_000;
/// The largest linear memory a package may have.
pub(super) const MEMORY: usize = 16 * 1024 * 1024;
/// The largest string a host call takes.
const MAX_ARGUMENT: usize = 64 * 1024;

#[cfg(feature = "blitz-ui")]
mod wasm {
    use super::*;
    use wasmi::{Caller, Config, Engine, Extern, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

    struct Data {
        limits: StoreLimits,
        /// The context of the event being handled; `None` between events.
        context: Option<Context>,
    }

    pub(in crate::desktop::plugins) struct Wasm {
        store: Store<Data>,
        memory: Memory,
        alloc: TypedFunc<i32, i32>,
        event: TypedFunc<(i32, i32), i32>,
    }

    fn describe(error: &wasmi::Error) -> String {
        match error.as_trap_code() {
            Some(wasmi::TrapCode::OutOfFuel) => t("превышен лимит вычислений на одно событие").into(),
            Some(code) => tf("ошибка выполнения: {}", &[&code]),
            None => error.to_string(),
        }
    }

    fn memory_of(caller: &Caller<'_, Data>) -> Option<Memory> {
        caller.get_export("memory").and_then(Extern::into_memory)
    }

    /// The bytes `[ptr, ptr + len)` of the module's memory.
    fn read(caller: &Caller<'_, Data>, ptr: i32, len: i32) -> Result<Vec<u8>, String> {
        let len = usize::try_from(len).map_err(|_| t("отрицательная длина").to_owned())?;
        let ptr = usize::try_from(ptr).map_err(|_| t("отрицательный адрес").to_owned())?;
        if len > MAX_ARGUMENT {
            return Err(tf("аргумент больше {} КБ", &[&(MAX_ARGUMENT / 1024)]));
        }
        let memory = memory_of(caller).ok_or(t("модуль не экспортирует memory"))?;
        let mut bytes = vec![0; len];
        memory.read(caller, ptr, &mut bytes).map_err(|_| t("адрес за пределами памяти").to_owned())?;
        Ok(bytes)
    }

    fn text(caller: &Caller<'_, Data>, ptr: i32, len: i32) -> Result<String, String> {
        String::from_utf8(read(caller, ptr, len)?).map_err(|_| t("строка не в UTF-8").to_owned())
    }

    /// Runs a host call against the event's context: 0 when it succeeds, -1 with the reason
    /// in the log when it does not.
    fn host(caller: &mut Caller<'_, Data>, call: impl FnOnce(&mut Caller<'_, Data>) -> Result<i32, String>) -> i32 {
        if caller.data().context.is_none() {
            return -1;
        }
        match call(caller) {
            Ok(code) => code,
            Err(reason) => {
                if let Some(context) = caller.data_mut().context.as_mut() {
                    context.log(&tf("отказано: {}", &[&reason]));
                }
                -1
            }
        }
    }

    fn context<'a>(caller: &'a mut Caller<'_, Data>) -> &'a mut Context {
        caller.data_mut().context.as_mut().expect("checked by host()")
    }

    fn link(linker: &mut Linker<Data>) -> Result<(), wasmi::Error> {
        linker.func_wrap("juniper", "log", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let line = text(caller, ptr, len)?;
                context(caller).log(&line);
                Ok(0)
            })
        })?;
        linker.func_wrap("juniper", "notify", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let message = text(caller, ptr, len)?;
                context(caller).notify(&message).map(|()| 0)
            })
        })?;
        linker.func_wrap("juniper", "player", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let action = text(caller, ptr, len)?;
                context(caller).player(&action).map(|()| 0)
            })
        })?;
        linker.func_wrap("juniper", "navigate", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let page = text(caller, ptr, len)?;
                context(caller).navigate(&page).map(|()| 0)
            })
        })?;
        linker.func_wrap("juniper", "set_view", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let json = text(caller, ptr, len)?;
                context(caller).set_view(&json).map(|()| 0)
            })
        })?;
        linker.func_wrap(
            "juniper",
            "storage_set",
            |mut caller: Caller<'_, Data>, key_ptr: i32, key_len: i32, value_ptr: i32, value_len: i32| -> i32 {
                host(&mut caller, |caller| {
                    let key = text(caller, key_ptr, key_len)?;
                    let value = text(caller, value_ptr, value_len)?;
                    let value = serde_json::from_str::<Value>(&value).map_err(|error| tf("значение не JSON: {}", &[&error]))?;
                    context(caller).storage_set(&key, value).map(|()| 0)
                })
            },
        )?;
        // Writes the value's JSON to `out` when it fits in `out_cap` bytes, and returns its
        // length either way, so the module can retry with a larger buffer.
        linker.func_wrap(
            "juniper",
            "storage_get",
            |mut caller: Caller<'_, Data>, key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32| -> i32 {
                host(&mut caller, |caller| {
                    let key = text(caller, key_ptr, key_len)?;
                    let json = serde_json::to_vec(&context(caller).storage_get(&key)?).map_err(|error| error.to_string())?;
                    let length = i32::try_from(json.len()).map_err(|_| t("значение слишком большое").to_owned())?;
                    if length <= out_cap {
                        let out = usize::try_from(out_ptr).map_err(|_| t("отрицательный адрес").to_owned())?;
                        let memory = memory_of(caller).ok_or(t("модуль не экспортирует memory"))?;
                        memory.write(&mut *caller, out, &json).map_err(|_| t("адрес за пределами памяти").to_owned())?;
                    }
                    Ok(length)
                })
            },
        )?;
        // Makes an HTTPS request (`network`) and writes the response's JSON like `storage_get`:
        // when it does not fit, the length comes back and the same request again gets the
        // same response, without a second trip to the site.
        linker.func_wrap(
            "juniper",
            "http",
            |mut caller: Caller<'_, Data>, req_ptr: i32, req_len: i32, out_ptr: i32, out_cap: i32| -> i32 {
                host(&mut caller, |caller| {
                    let request = text(caller, req_ptr, req_len)?;
                    let json = context(caller).http(&request)?;
                    let length = i32::try_from(json.len()).map_err(|_| t("ответ слишком большой").to_owned())?;
                    if length <= out_cap {
                        let out = usize::try_from(out_ptr).map_err(|_| t("отрицательный адрес").to_owned())?;
                        let memory = memory_of(caller).ok_or(t("модуль не экспортирует memory"))?;
                        memory.write(&mut *caller, out, &json).map_err(|_| t("адрес за пределами памяти").to_owned())?;
                    } else {
                        context(caller).hold_response(request, json);
                    }
                    Ok(length)
                })
            },
        )?;
        linker.func_wrap("juniper", "open_url", |mut caller: Caller<'_, Data>, ptr: i32, len: i32| -> i32 {
            host(&mut caller, |caller| {
                let url = text(caller, ptr, len)?;
                context(caller).open_url(&url).map(|()| 0)
            })
        })?;
        // Milliseconds since the Unix epoch; -1 outside an event.
        linker.func_wrap("juniper", "now", |caller: Caller<'_, Data>| -> i64 {
            caller.data().context.as_ref().map_or(-1, Context::now)
        })?;
        Ok(())
    }

    pub(in crate::desktop::plugins) fn start(bytes: &[u8]) -> Result<Wasm, String> {
        let mut config = Config::default();
        config.consume_fuel(true);
        config.set_max_recursion_depth(512);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, bytes).map_err(|error| tf("модуль не загрузился: {}", &[&error]))?;
        let limits = StoreLimitsBuilder::new().memory_size(MEMORY).memories(1).tables(1).table_elements(10_000).instances(1).build();
        let mut store = Store::new(&engine, Data { limits, context: None });
        store.limiter(|data| &mut data.limits);
        store.set_fuel(FUEL).map_err(|error| error.to_string())?;
        let mut linker = Linker::new(&engine);
        link(&mut linker).map_err(|error| error.to_string())?;
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| tf("модуль не запустился: {}", &[&describe(&error)]))?;
        let memory = instance.get_memory(&store, "memory").ok_or(t("модуль не экспортирует memory"))?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "juniper_alloc")
            .map_err(|_| t("нет экспорта juniper_alloc(i32) -> i32").to_owned())?;
        let event = instance
            .get_typed_func::<(i32, i32), i32>(&store, "juniper_event")
            .map_err(|_| t("нет экспорта juniper_event(i32, i32) -> i32").to_owned())?;
        Ok(Wasm { store, memory, alloc, event })
    }

    impl Wasm {
        fn call(&mut self, event: &[u8]) -> Result<i32, String> {
            self.store.set_fuel(FUEL).map_err(|error| error.to_string())?;
            let len = i32::try_from(event.len()).map_err(|_| t("событие слишком большое").to_owned())?;
            let ptr = self.alloc.call(&mut self.store, len).map_err(|error| describe(&error))?;
            let offset = usize::try_from(ptr).map_err(|_| t("juniper_alloc вернул отрицательный адрес").to_owned())?;
            self.memory.write(&mut self.store, offset, event).map_err(|_| t("juniper_alloc вернул адрес за пределами памяти").to_owned())?;
            self.event.call(&mut self.store, (ptr, len)).map_err(|error| describe(&error))
        }
    }

    impl Logic for Wasm {
        fn deliver(&mut self, event: &Value, context: &mut Context) -> Result<(), String> {
            let json = serde_json::to_vec(event).map_err(|error| error.to_string())?;
            // The store owns the context while the module runs, and hands it back after.
            let placeholder = Context::new(context.plugin, Default::default(), Default::default());
            self.store.data_mut().context = Some(std::mem::replace(context, placeholder));
            let result = self.call(&json);
            *context = self.store.data_mut().context.take().expect("the context stays in the store");
            match result? {
                0 => Ok(()),
                code => Err(tf("juniper_event вернул {}", &[&code])),
            }
        }
    }
}

#[cfg(feature = "blitz-ui")]
pub(super) fn start(bytes: &[u8]) -> Result<Box<dyn Logic>, String> {
    wasm::start(bytes).map(|wasm| Box::new(wasm) as Box<dyn Logic>)
}

/// The WebView build has no plugin runtime: packages keep their declarative parts.
#[cfg(not(feature = "blitz-ui"))]
pub(super) fn start(_bytes: &[u8]) -> Result<Box<dyn Logic>, String> {
    Err(t("логика пакетов работает только в основной сборке").into())
}
