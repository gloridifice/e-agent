use super::{document, windows::Wake};
use ::windows::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::DirectComposition::*,
        System::Com::{IStream, STREAM_SEEK_END, STREAM_SEEK_SET},
        UI::Shell::SHCreateMemStream,
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};
use e_runtime::component_theme::ComponentTheme;
use std::{cell::Cell, rc::Rc};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use yummy_gpui::kit::{Bounds, Pixels, Point};

const INLINE_DOCUMENT: &str = "data:text/html;charset=utf-8;base64,";

pub(super) const MOUSE_MOVE: COREWEBVIEW2_MOUSE_EVENT_KIND = COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE;

pub(super) struct Environment {
    pub raw: ICoreWebView2Environment3,
    _directory: tempfile::TempDir,
}

impl Environment {
    pub fn create(done: impl FnOnce(Option<Self>) + 'static) -> anyhow::Result<()> {
        let dir = tempfile::Builder::new()
            .prefix("e-desktop-webview2-")
            .tempdir()?;
        let path = HSTRING::from(dir.path().as_os_str());
        let handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                done(hr.ok().and_then(|()| env?.cast().ok()).map(|raw| Self {
                    raw,
                    _directory: dir,
                }));
                Ok(())
            }));
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &path,
                None::<&ICoreWebView2EnvironmentOptions>,
                &handler,
            )?;
        }
        Ok(())
    }
}

pub(super) struct Composition {
    hwnd: HWND,
    device: IDCompositionDevice,
    root: IDCompositionVisual,
    _target: IDCompositionTarget,
}

impl Composition {
    pub fn new(hwnd: HWND) -> windows::core::Result<Self> {
        unsafe {
            let device: IDCompositionDevice = DCompositionCreateDevice(None)?;
            let target = device.CreateTargetForHwnd(hwnd, true)?;
            let root = device.CreateVisual()?;
            target.SetRoot(&root)?;
            device.Commit()?;
            Ok(Self {
                hwnd,
                device,
                root,
                _target: target,
            })
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Layout {
    pub bounds: Bounds<Pixels>,
    pub visible: Bounds<Pixels>,
    pub scale: f32,
    pub radius: f32,
}

pub(super) struct Page {
    pub height: Cell<(f32, bool)>,
    pub loaded: Cell<bool>,
    pub failed: Cell<bool>,
}

impl Default for Page {
    fn default() -> Self {
        Self {
            height: Cell::new((document::INITIAL_HEIGHT, false)),
            loaded: Cell::default(),
            failed: Cell::default(),
        }
    }
}

pub(super) struct Browser {
    controller: ICoreWebView2Controller3,
    composition: ICoreWebView2CompositionController,
    web: ICoreWebView2,
    parent: Rc<Composition>,
    visual: IDCompositionVisual,
    clip: IDCompositionRectangleClip,
    attached: Cell<bool>,
    layout: Cell<Option<Layout>>,
}

impl Browser {
    pub fn create(
        environment: &Environment,
        hwnd: HWND,
        done: impl FnOnce(Option<ICoreWebView2CompositionController>) + 'static,
    ) -> windows::core::Result<()> {
        let cb = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
            move |hr, controller| {
                done(hr.ok().and(controller));
                Ok(())
            },
        ));
        unsafe {
            environment
                .raw
                .CreateCoreWebView2CompositionController(hwnd, &cb)
        }
    }

    pub fn new(
        composition: ICoreWebView2CompositionController,
        parent: Rc<Composition>,
        environment: &Environment,
        source: &str,
        theme: &ComponentTheme,
        page: Rc<Page>,
        wake: Rc<Wake>,
    ) -> windows::core::Result<Self> {
        let controller: ICoreWebView2Controller = composition.cast()?;
        let result = (|| unsafe {
            let visual = parent.device.CreateVisual()?;
            let clip = parent.device.CreateRectangleClip()?;
            visual.SetClip(&clip)?;
            let web = controller.CoreWebView2()?;
            let controller3: ICoreWebView2Controller3 = controller.cast()?;
            controller3.SetBoundsMode(COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS)?;
            controller3.SetShouldDetectMonitorScaleChanges(false)?;
            controller
                .cast::<ICoreWebView2Controller4>()?
                .SetAllowExternalDrop(false)?;
            sandbox(&web, environment, page, wake)?;
            let browser = Self {
                controller: controller3,
                composition,
                web,
                parent,
                visual,
                clip,
                attached: Cell::default(),
                layout: Cell::default(),
            };
            browser.background(theme)?;
            browser.composition.SetRootVisualTarget(&browser.visual)?;
            browser.controller.SetIsVisible(true)?;
            browser
                .web
                .NavigateToString(&HSTRING::from(document::wrap(source, theme)))?;
            Ok(browser)
        })();
        if result.is_err() {
            unsafe {
                let _ = controller.Close();
            }
        }
        result
    }

    fn background(&self, theme: &ComponentTheme) -> windows::core::Result<()> {
        let rgb =
            u32::from_str_radix(theme.colors.panel.trim_start_matches('#'), 16).unwrap_or_default();
        unsafe {
            self.controller
                .SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                    A: 255,
                    R: (rgb >> 16) as u8,
                    G: (rgb >> 8) as u8,
                    B: rgb as u8,
                })
        }
    }

    pub fn theme(&self, theme: &ComponentTheme) -> windows::core::Result<()> {
        self.background(theme)?;
        let css = serde_json::to_string(&document::theme_css(theme)).expect("serialize CSS string");
        let script = format!(
            "(()=>{{let s=document.getElementById('e-theme-vars');if(!s){{s=document.createElement('style');s.id='e-theme-vars';document.head.prepend(s);}}s.textContent={css};}})()"
        );
        unsafe {
            self.web.ExecuteScript(
                &HSTRING::from(script),
                None::<&ICoreWebView2ExecuteScriptCompletedHandler>,
            )
        }
    }

    pub fn position(&self, next: Layout) -> windows::core::Result<bool> {
        let previous = self.layout.get();
        if previous == Some(next) {
            return Ok(false);
        }
        let Layout {
            bounds,
            visible,
            scale,
            radius,
        } = next;
        let pixels = |p: Pixels| (f32::from(p) * scale).round();
        let (left, top) = (pixels(bounds.left()), pixels(bounds.top()));
        let (w, h) = (pixels(bounds.right()) - left, pixels(bounds.bottom()) - top);
        let (l, t) = (pixels(visible.left()) - left, pixels(visible.top()) - top);
        let (r, b) = (
            pixels(visible.right()) - left,
            pixels(visible.bottom()) - top,
        );
        let radius = (radius * scale).min(w.min(h) * 0.5);
        let corner = |unclipped| if unclipped { radius } else { 0. };
        let resized = previous.is_none_or(|p| {
            p.scale != scale
                || pixels(p.bounds.right()) - pixels(p.bounds.left()) != w
                || pixels(p.bounds.bottom()) - pixels(p.bounds.top()) != h
        });
        unsafe {
            self.visual.SetOffsetX2(left)?;
            self.visual.SetOffsetY2(top)?;
            if resized {
                self.controller.SetRasterizationScale(f64::from(scale))?;
                self.controller.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: w as i32,
                    bottom: h as i32,
                })?;
            }
            self.clip.SetLeft2(l)?;
            self.clip.SetTop2(t)?;
            self.clip.SetRight2(r)?;
            self.clip.SetBottom2(b)?;
            let tl = corner(l == 0. && t == 0.);
            let tr = corner(r == w && t == 0.);
            let bl = corner(l == 0. && b == h);
            let br = corner(r == w && b == h);
            self.clip.SetTopLeftRadiusX2(tl)?;
            self.clip.SetTopLeftRadiusY2(tl)?;
            self.clip.SetTopRightRadiusX2(tr)?;
            self.clip.SetTopRightRadiusY2(tr)?;
            self.clip.SetBottomLeftRadiusX2(bl)?;
            self.clip.SetBottomLeftRadiusY2(bl)?;
            self.clip.SetBottomRightRadiusX2(br)?;
            self.clip.SetBottomRightRadiusY2(br)?;
            self.parent.device.Commit()?;
        }
        self.layout.set(Some(next));
        Ok(resized)
    }

    pub fn attach(&self, attach: bool) -> windows::core::Result<()> {
        if self.attached.get() == attach {
            return Ok(());
        }
        unsafe {
            if attach {
                self.parent
                    .root
                    .AddVisual(&self.visual, true, None::<&IDCompositionVisual>)?;
            } else {
                self.parent.root.RemoveVisual(&self.visual)?;
            }
            self.attached.set(attach);
            self.parent.device.Commit()
        }
    }

    pub fn mouse(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        point: Point<Pixels>,
        keys: i32,
        data: u32,
        captured: bool,
    ) -> bool {
        let Some(layout) = self.layout.get() else {
            return false;
        };
        // Composition input can activate the native window. Hidden fixtures own
        // synthetic GPUI input only and must not take desktop focus or capture.
        if !self.attached.get()
            || (!captured && !layout.visible.contains(&point))
            || unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.parent.hwnd.0)
                    == 0
            }
        {
            return false;
        }
        let pixels = |p: Pixels| (f32::from(p) * layout.scale).round() as i32;
        let point = POINT {
            x: pixels(point.x) - pixels(layout.bounds.left()),
            y: pixels(point.y) - pixels(layout.bounds.top()),
        };
        unsafe {
            self.composition
                .SendMouseInput(
                    kind,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(keys),
                    data,
                    point,
                )
                .is_ok()
        }
    }

    pub fn capture(
        &self,
        done: impl FnOnce(Option<Vec<u8>>) + 'static,
    ) -> windows::core::Result<()> {
        let stream = unsafe { SHCreateMemStream(None) }.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY)
        })?;
        let output = stream.clone();
        let callback = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
            done(hr.ok().and_then(|()| read_png(&output).ok().flatten()));
            Ok(())
        }));
        unsafe {
            self.web.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &callback,
            )
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.attach(false);
        unsafe {
            let _ = self.controller.Close();
        }
    }
}

fn read_png(stream: &IStream) -> windows::core::Result<Option<Vec<u8>>> {
    unsafe {
        let mut length = 0;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut length))?;
        if length == 0 || length > 32 * 1024 * 1024 {
            return Ok(None);
        }
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut data = vec![0; length as usize];
        let mut read = 0;
        stream
            .Read(data.as_mut_ptr().cast(), length as u32, Some(&mut read))
            .ok()?;
        data.truncate(read as usize);
        Ok(Some(data))
    }
}

fn sandbox(
    web: &ICoreWebView2,
    env: &Environment,
    page: Rc<Page>,
    wake: Rc<Wake>,
) -> windows::core::Result<()> {
    let mut token = 0;
    unsafe {
        let settings = web.Settings()?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetIsScriptEnabled(true)?;
        settings.SetIsWebMessageEnabled(true)?;
        settings
            .cast::<ICoreWebView2Settings3>()?
            .SetAreBrowserAcceleratorKeysEnabled(false)?;
        let autofill: ICoreWebView2Settings4 = settings.cast()?;
        autofill.SetIsGeneralAutofillEnabled(false)?;
        autofill.SetIsPasswordAutosaveEnabled(false)?;
        settings
            .cast::<ICoreWebView2Settings5>()?
            .SetIsPinchZoomEnabled(false)?;
        settings
            .cast::<ICoreWebView2Settings6>()?
            .SetIsSwipeNavigationEnabled(false)?;

        let deny = env.raw.CreateWebResourceResponse(
            None::<&IStream>,
            403,
            windows::core::w!("Forbidden"),
            windows::core::w!(""),
        )?;
        web.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                windows::core::w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        web.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let uri = args.Request().and_then(|r| string(|out| r.Uri(out)));
                    if !uri.is_ok_and(|uri| {
                        uri == "about:blank" || uri.starts_with("data:") || uri.starts_with("blob:")
                    }) {
                        args.SetResponse(&deny)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        let initial = Rc::new(Cell::new(None));
        let navigation = initial.clone();
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    // NavigateToString can use a data URI for the initial document
                    // even though it exposes about:blank as the document's origin.
                    let allowed = navigation.get().is_none()
                        && string(|out| args.Uri(out)).is_ok_and(|uri| {
                            uri == "about:blank" || uri.starts_with(INLINE_DOCUMENT)
                        });
                    if allowed {
                        let mut id = 0;
                        args.NavigationId(&mut id)?;
                        navigation.set(Some(id));
                    } else {
                        args.SetCancel(true)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_FrameNavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    if let Ok(persistence) =
                        args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()
                    {
                        persistence.SetSavesInProfile(false)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetCancel(true)?;
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.cast::<ICoreWebView2_18>()?
            .add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        let (status, wake_load) = (page.clone(), wake.clone());
        web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut id = 0;
                args.NavigationId(&mut id)?;
                if initial.get().is_none_or(|initial| initial == id) && !status.loaded.get() {
                    let mut success = windows::core::BOOL::default();
                    args.IsSuccess(&mut success)?;
                    status.loaded.set(success.as_bool());
                    status.failed.set(!success.as_bool());
                    if !success.as_bool() {
                        let mut error = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                        let _ = args.WebErrorStatus(&mut error);
                        eprintln!("HTML component navigation failed ({})", error.0);
                    }
                    wake_load.refresh();
                }
                Ok(())
            })),
            &mut token,
        )?;
        let (status, wake_fail) = (page.clone(), wake.clone());
        web.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                status.failed.set(true);
                wake_fail.refresh();
                Ok(())
            })),
            &mut token,
        )?;
        web.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args
                    && string(|out| args.Source(out)).is_ok_and(|source| {
                        source == "about:blank" || source.starts_with(INLINE_DOCUMENT)
                    })
                    && let Ok(json) = string(|out| args.WebMessageAsJson(out))
                    && let Some(height) = document::height_message(&json)
                    && page.height.replace(height) != height
                {
                    wake.refresh();
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

fn string(
    read: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    let mut out = PWSTR::null();
    read(&mut out)?;
    if out.is_null() {
        return Ok(String::new());
    }
    unsafe {
        let result = out.to_string();
        CoTaskMemFree(Some(out.0.cast()));
        Ok(result?)
    }
}
