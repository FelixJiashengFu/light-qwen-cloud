//! Host API references: DeepSeek Harness dsh-client-ui-slots and
//! dsh-client-ui-sidebar-right, contract/slots.d.ts. React is provided
//! by the existing Harness instance and creates only the two mount points.
use crate::{
    runtime::Runtime,
    view::{Kind, View},
};
use js_sys::{Array, Function, Object, Reflect};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::Element;

const PACKAGE: &str = "dsh-light-qwen-cloud";
const KIND: &str = "light-qwen-cloud";
const COMPOSER: &str = "conversation.input.left";
const PANE: &str = "sidebar.right.pane.tab";
const CSS: &str = include_str!("panel.css");

pub fn get(object: &JsValue, key: &str) -> JsValue {
    Reflect::get(object, &key.into()).unwrap_or(JsValue::UNDEFINED)
}
fn obj(pairs: &[(&str, JsValue)]) -> JsValue {
    let target = Object::new();
    for (k, v) in pairs {
        let _ = Reflect::set(&target, &JsValue::from_str(k), v);
    }
    target.into()
}
fn method(object: &JsValue, name: &str) -> Result<Function, JsValue> {
    get(object, name)
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str(name))
}
fn call(target: &JsValue, name: &str, args: &[JsValue]) -> Result<JsValue, JsValue> {
    let a = Array::from_iter(args.iter());
    method(target, name)?.apply(target, &a)
}
fn call0(f: &JsValue) -> JsValue {
    f.dyn_ref::<Function>()
        .and_then(|f| f.call0(&JsValue::UNDEFINED).ok())
        .unwrap_or_default()
}

pub fn open(ctx: &JsValue) -> Result<(), JsValue> {
    let bar = call(ctx, "get", &["sidebarRight".into()])?;
    call(
        &bar,
        "openTab",
        &[KIND.into(), obj(&[("params", Object::new().into())])],
    )?;
    Ok(())
}
pub fn close(ctx: &JsValue, id: &str) -> Result<(), JsValue> {
    let bar = call(ctx, "get", &["sidebarRight".into()])?;
    call(&bar, "close", &[id.into()])?;
    Ok(())
}

fn callback0(cb: impl FnMut() -> JsValue + 'static) -> JsValue {
    Closure::<dyn FnMut() -> JsValue>::new(cb).into_js_value()
}
fn callback(cb: impl FnMut(JsValue) -> JsValue + 'static) -> JsValue {
    Closure::<dyn FnMut(JsValue) -> JsValue>::new(cb).into_js_value()
}

fn element_ref(app: Rc<Runtime>, kind: Kind, session: String, tab_id: String) -> JsValue {
    let view = RefCell::<Option<Rc<View>>>::default();
    callback(move |el| {
        // React calls the same ref with null when a tab or composer is removed.
        if let Some(previous) = view.borrow_mut().take() {
            previous.retain_draft(&app);
        }
        if let Ok(element) = el.dyn_into::<Element>() {
            *view.borrow_mut() = Some(View::mount(&app, kind, &session, &tab_id, element));
        } else if kind == Kind::Panel {
            app.paint();
        }
        JsValue::UNDEFINED
    })
}

fn component(app: Rc<Runtime>, react: JsValue, kind: Kind) -> JsValue {
    callback(move |props| {
        let session = get(&props, "sessionId").as_string().unwrap_or_default();
        let tab_id = if kind == Kind::Panel {
            let info = call0(&get(&props, "useTabInfo"));
            get(&get(&info, "tab"), "id")
                .as_string()
                .unwrap_or_default()
        } else {
            String::new()
        };
        let deps = Array::of2(&session.as_str().into(), &tab_id.as_str().into());
        let active = Rc::clone(&app);
        let factory = callback0(move || {
            element_ref(Rc::clone(&active), kind, session.clone(), tab_id.clone())
        });
        let Ok(reference) = call(&react, "useMemo", &[factory, deps.into()]) else {
            return JsValue::NULL;
        };
        let (tag, class) = match kind {
            Kind::Toggle => ("span", "lqc-switch"),
            Kind::Panel => ("div", "lqc"),
        };
        call(
            &react,
            "createElement",
            &[
                tag.into(),
                obj(&[("className", class.into()), ("ref", reference)]),
            ],
        )
        .unwrap_or(JsValue::NULL)
    })
}

fn register_slot(app: &Rc<Runtime>, react: &JsValue, kind: Kind) -> Result<(), JsValue> {
    let slots = get(&app.ctx, "slots");
    let (seat, options) = match kind {
        Kind::Toggle => (
            COMPOSER,
            obj(&[
                ("name", COMPOSER.into()),
                ("id", "dsh-light-qwen-cloud-toggle".into()),
                ("order", (-99).into()),
            ]),
        ),
        Kind::Panel => (
            PANE,
            obj(&[
                ("name", PANE.into()),
                ("key", KIND.into()),
                ("inject", callback(move |sid| obj(&[("sessionId", sid)]))),
            ]),
        ),
    };
    let element = component(Rc::clone(app), react.clone(), kind);
    let registration = slots.clone();
    let setup = callback0(move || {
        call(
            &registration,
            "register",
            &[options.clone(), element.clone()],
        )
        .unwrap_or_default()
    });
    call(&slots, "inject", &[seat.into(), setup])?;
    Ok(())
}

fn apply(ctx: &JsValue, react: &JsValue) -> Result<(), JsValue> {
    let app = Runtime::new(ctx.clone());
    let active = Rc::clone(&app);
    let setup = callback0(move || {
        let style = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| {
                let style = document.create_element("style").ok()?;
                style.set_attribute("data-plugin", PACKAGE).ok()?;
                style.set_text_content(Some(CSS));
                document.head()?.append_child(&style).ok()?;
                Some(style)
            });
        active.start();
        let active = Rc::clone(&active);
        callback0(move || {
            active.dispose();
            if let Some(style) = &style {
                style.remove();
            }
            JsValue::UNDEFINED
        })
    });
    call(
        ctx,
        "effect",
        &[setup, "Light QwenCloud · UI lifecycle".into()],
    )?;
    register_slot(&app, react, Kind::Toggle)?;
    let parent = ctx.clone();
    let add_tab = callback(move |injected| {
        let Ok(tabs) = call(&injected, "get", &["sidebarRightTabs".into()]) else {
            return JsValue::UNDEFINED;
        };
        let setup = callback0(move || {
            let definition = obj(&[
                ("id", KIND.into()),
                ("kind", KIND.into()),
                ("priority", "extension".into()),
                ("keepMounted", true.into()),
                ("title", callback0(|| "Light QwenCloud".into())),
            ]);
            call(&tabs, "register", &[definition]).unwrap_or_default()
        });
        let _ = call(
            &parent,
            "effect",
            &[setup, "Light QwenCloud · sidebar tab".into()],
        );
        JsValue::UNDEFINED
    });
    call(
        ctx,
        "inject",
        &[Array::of1(&"sidebarRightTabs".into()).into(), add_tab],
    )?;
    register_slot(&app, react, Kind::Panel)?;
    Ok(())
}

#[wasm_bindgen(start)]
pub fn register() -> Result<(), JsValue> {
    let global = js_sys::global();
    let loader = get(&global, "__ModuleLoader__");
    let factory = callback(|require| {
        let Ok(require) = require.dyn_into::<Function>() else {
            return JsValue::UNDEFINED;
        };
        let Ok(react) = require.call1(&JsValue::UNDEFINED, &"react".into()) else {
            return JsValue::UNDEFINED;
        };
        let apply_cb = callback(move |ctx| {
            if apply(&ctx, &react).is_err() {
                web_sys::console::error_1(
                    &"Light QwenCloud 无法注册侧栏。请检查 Harness 版本。".into(),
                );
            }
            JsValue::UNDEFINED
        });
        obj(&[
            ("apply", apply_cb),
            ("inject", Array::of1(&"slots".into()).into()),
        ])
    });
    let entry = obj(&[("id", PACKAGE.into()), ("factory", factory)]);
    call(&loader, "load", &[entry])?;
    Ok(())
}
