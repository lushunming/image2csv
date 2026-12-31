use std::{path::{Path, PathBuf}, sync::Arc};

use anyhow::{anyhow, bail};
use gpui::{
    App, AppContext, Bounds, ClipboardEntry, Context, FocusHandle, Focusable, Image, ImageFormat,
    ImageSource, KeyBinding, PathPromptOptions, Render, SharedString, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, div, img, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use image::ImageFormat as DynImageFormat;
use pdf_table_extractor::{
    CsvExportOptions, DeviceMode, ExtractionConfig, FormulaGuardMode, InputSource,
    extract_tables, render_group_csv_text,
};
use rust_xlsxwriter::Workbook;

actions!(image2csv, [ChooseImage, PasteImage, StartConvert]);

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Csv,
    Xlsx,
}

struct LoadedImage {
    bytes: Vec<u8>,
    hint: String,
    preview: ImageSource,
    name: SharedString,
}

struct AppState {
    image: Option<LoadedImage>,
    workdir: Option<PathBuf>,
    format: OutputFormat,
    busy: bool,
    status: SharedString,
    output_path: Option<PathBuf>,
    focus_handle: FocusHandle,
}

impl Focusable for AppState {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn default_workdir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn image_format_from_path(path: &Path) -> anyhow::Result<(ImageFormat, &'static str)> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => Ok((ImageFormat::Png, "png")),
        "jpg" | "jpeg" => Ok((ImageFormat::Jpeg, "jpg")),
        "webp" => Ok((ImageFormat::Webp, "webp")),
        "bmp" => Ok((ImageFormat::Bmp, "bmp")),
        "tif" | "tiff" => Ok((ImageFormat::Tiff, "tiff")),
        _ => bail!("仅支持 PNG / JPG / WebP / BMP / TIFF 图片"),
    }
}

fn image_format_from_clipboard(format: ImageFormat) -> anyhow::Result<(ImageFormat, &'static str)> {
    match format {
        ImageFormat::Png => Ok((ImageFormat::Png, "png")),
        ImageFormat::Jpeg => Ok((ImageFormat::Jpeg, "jpg")),
        ImageFormat::Webp => Ok((ImageFormat::Webp, "webp")),
        ImageFormat::Bmp => Ok((ImageFormat::Bmp, "bmp")),
        ImageFormat::Tiff => Ok((ImageFormat::Tiff, "tiff")),
        _ => bail!("剪贴板图片格式不受提取器支持（需要 PNG / JPG / WebP / BMP / TIFF）"),
    }
}

fn dyn_to_gpui_format(format: DynImageFormat) -> anyhow::Result<(ImageFormat, &'static str)> {
    match format {
        DynImageFormat::Png => Ok((ImageFormat::Png, "png")),
        DynImageFormat::Jpeg => Ok((ImageFormat::Jpeg, "jpg")),
        DynImageFormat::WebP => Ok((ImageFormat::Webp, "webp")),
        DynImageFormat::Bmp => Ok((ImageFormat::Bmp, "bmp")),
        DynImageFormat::Tiff => Ok((ImageFormat::Tiff, "tiff")),
        _ => bail!("不支持的图片格式"),
    }
}

fn loaded_image(bytes: Vec<u8>, format: ImageFormat, ext: &str, name: SharedString) -> anyhow::Result<LoadedImage> {
    // 解码校验，确保按钮只在图片真正加载完成后可用
    let guessed = image::guess_format(&bytes).map_err(|e| anyhow!("无法识别图片: {e}"))?;
    image::load_from_memory(&bytes).map_err(|e| anyhow!("图片解码失败: {e}"))?;
    let _ = dyn_to_gpui_format(guessed)?;
    let preview = ImageSource::Image(Arc::new(Image::from_bytes(format, bytes.clone())));
    Ok(LoadedImage { bytes, hint: format!("pasted.{ext}"), preview, name })
}

/// 可读且不易重名的输出名：图片名_表格_年月日_时分秒.扩展名（重名自动加序号）。
fn output_filename(source: &str, format: OutputFormat, dir: &Path) -> PathBuf {
    let stem = source.rsplit_once('.').map_or(source, |(s, _)| s);
    let clean: String = stem.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .take(24)
        .collect();
    let clean = clean.trim_matches(|c: char| c == '_' || c == '.' || c == ' ');
    let base = if clean.is_empty() { "表格".to_owned() } else { format!("{clean}_表格") };
    let stamp = jiff::Zoned::now().strftime("%Y%m%d_%H%M%S").to_string();
    let ext = match format { OutputFormat::Csv => "csv", OutputFormat::Xlsx => "xlsx" };
    let first = dir.join(format!("{base}_{stamp}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 2.. {
        let candidate = dir.join(format!("{base}_{stamp}_{n}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

fn extract_and_export(bytes: Vec<u8>, hint: String, format: OutputFormat, target: PathBuf) -> anyhow::Result<String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let config = ExtractionConfig {
        device: DeviceMode::Auto,
        ocr_lang: "auto".to_owned(),
        utf8_bom: true,
        formula_guard: FormulaGuardMode::NonNumeric,
        ..ExtractionConfig::default()
    };

    let result = extract_tables(
        InputSource::Bytes { data: &bytes, filename_hint: Some(hint) },
        &config,
    )?;
    if result.groups.is_empty() {
        bail!("未识别到表格，请检查图片是否清晰或表格是否有明显边框");
    }

    let rows: usize = result.groups.iter().map(|g| g.len()).sum();
    let tables = result.groups.len();

    match format {
        OutputFormat::Csv => {
            let opts = CsvExportOptions {
                utf8_bom: true,
                formula_guard: FormulaGuardMode::NonNumeric,
                ..CsvExportOptions::default()
            };
            let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("table");
            let parent = target.parent().unwrap_or_else(|| Path::new("."));
            let mut written = Vec::new();
            for (i, group) in result.groups.iter().enumerate() {
                let path = if i == 0 {
                    target.clone()
                } else {
                    parent.join(format!("{stem}_{}.csv", i + 1))
                };
                std::fs::write(&path, render_group_csv_text(group, &opts)?)?;
                written.push(path);
            }
            Ok(format!("完成：{tables} 个表格 / {rows} 行，已保存 {} 个 CSV：{}", written.len(), written[0].display()))
        }
        OutputFormat::Xlsx => {
            let mut workbook = Workbook::new();
            for (i, group) in result.groups.iter().enumerate() {
                let sheet = workbook.add_worksheet();
                let name = format!("Table_{}", i + 1);
                sheet.set_name(&name)?;
                for (r, row) in group.csv_rows().iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        sheet.write_string(r as u32, c as u16, cell)?;
                    }
                }
            }
            workbook.save(&target)?;
            Ok(format!("完成：{tables} 个表格 / {rows} 行，已保存 {}", target.display()))
        }
    }
}

impl AppState {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            image: None,
            workdir: Some(default_workdir()),
            format: OutputFormat::Csv,
            busy: false,
            status: "请选择图片，或按 Ctrl+V 粘贴剪贴板图片".into(),
            output_path: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn set_workdir(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择工作目录（导出文件保存位置）".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    this.update(cx, |view, cx| {
                        view.workdir = Some(path.clone());
                        view.status = format!("工作目录：{}", path.display()).into();
                        cx.notify();
                    }).ok();
                }
            }
        }).detach();
    }

    fn choose_image(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择要转换的图片".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(path) = paths.into_iter().next() {
                    let read_path = path.clone();
                    let result = cx.background_executor().spawn(async move { std::fs::read(read_path) }).await;
                    let outcome = result
                        .map_err(|e| anyhow!("读取图片失败: {e}"))
                        .and_then(|bytes| {
                            let (fmt, ext) = image_format_from_path(&path)?;
                            Ok((bytes, fmt, ext, path))
                        });
                    this.update(cx, |view, cx| {
                        match outcome {
                            Ok((bytes, fmt, ext, path)) => {
                                let name: SharedString = path.file_name()
                                    .and_then(|s| s.to_str()).unwrap_or("image").into();
                                match loaded_image(bytes, fmt, ext, name.clone()) {
                                    Ok(image) => {
                                        view.image = Some(image);
                                        view.status = format!("已加载：{name}（点击「开始转换」导出）").into();
                                        view.output_path = None;
                                    }
                                    Err(e) => view.status = format!("{e:#}").into(),
                                }
                            }
                            Err(e) => view.status = format!("{e:#}").into(),
                        }
                        cx.notify();
                    }).ok();
                }
            }
        }).detach();
    }

    fn paste_image(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let clipboard = cx.read_from_clipboard();
        let outcome = match clipboard.and_then(|item| {
            item.entries.into_iter().find_map(|entry| match entry {
                ClipboardEntry::Image(img) => Some(img),
                _ => None,
            })
        }) {
            Some(img) => image_format_from_clipboard(img.format)
                .and_then(|(fmt, ext)| loaded_image(img.bytes, fmt, ext, "剪贴板图片".into())),
            None => Err(anyhow!("剪贴板中没有可用图片")),
        };
        match outcome {
            Ok(image) => {
                self.image = Some(image);
                self.status = "已加载剪贴板图片（点击「开始转换」导出）".into();
                self.output_path = None;
            }
            Err(e) => self.status = format!("{e:#}").into(),
        }
        cx.notify();
    }

    fn start_convert(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(input) = self.image.as_ref() else {
            self.status = "请先选择或粘贴图片".into();
            cx.notify();
            return;
        };
        let Some(workdir) = self.workdir.clone() else {
            self.status = "请先设置工作目录".into();
            cx.notify();
            return;
        };
        let bytes = input.bytes.clone();
        let hint = input.hint.clone();
        let format = self.format;
        let target = output_filename(&input.name, format, &workdir);

        self.busy = true;
        self.status = format!("正在识别表格…输出：{}", target.display()).into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let export_path = target.clone();
            let outcome = cx.background_executor()
                .spawn(async move { extract_and_export(bytes, hint, format, export_path) })
                .await;

            this.update(cx, |view, cx| {
                view.busy = false;
                match outcome {
                    Ok(msg) => {
                        view.status = msg.into();
                        view.output_path = Some(target);
                    }
                    Err(e) => view.status = format!("转换失败：{e:#}").into(),
                }
                cx.notify();
            }).ok();
        }).detach();
    }
}

fn button(label: &'static str, enabled: bool, cx: &mut Context<AppState>, action: impl Fn(&mut AppState, &mut Context<AppState>) + 'static) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(SharedString::from(label))
        .px_4()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(0x3b82f6))
        .flex()
        .items_center()
        .justify_center()
        .child(label);
    if enabled {
        base.bg(rgb(0x3b82f6))
            .text_color(rgb(0xffffff))
            .hover(|style| style.bg(rgb(0x2563eb)))
            .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
    } else {
        base.bg(rgb(0x333845)).text_color(rgb(0x888c99)).border_color(rgb(0x333845))
    }
}

fn toggle_button(label: &'static str, selected: bool, cx: &mut Context<AppState>, action: impl Fn(&mut AppState, &mut Context<AppState>) + 'static) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(SharedString::from(label))
        .px_4()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .border_2()
        .flex()
        .items_center()
        .justify_center()
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| action(this, cx)));
    if selected {
        base.bg(rgb(0x2563eb))
            .border_color(rgb(0x93c5fd))
            .text_color(rgb(0xffffff))
            .font_weight(gpui::FontWeight::SEMIBOLD)
    } else {
        base.bg(rgb(0x252a36))
            .border_color(rgb(0x3b4254))
            .text_color(rgb(0x9aa1b2))
    }
}

impl Render for AppState {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.image.is_some() && !self.busy;
        let preview = self.image.as_ref().map(|i| i.preview.clone());
        let status = self.status.clone();
        let output = self.output_path.clone();
        let workdir = self.workdir.clone().unwrap_or_default();

        div()
            .size_full()
            .flex()
            .flex_row()
            .bg(rgb(0x16181d))
            .text_color(rgb(0xe8eaf0))
            .track_focus(&self.focus_handle)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .border_r_1()
                    .border_color(rgb(0x2b2f3a))
                    .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child("图片预览"))
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(rgb(0x20232b))
                            .when_some(preview, |el, source| {
                                el.child(img(source).max_w_full().max_h_full())
                            })
                            .when(self.image.is_none(), |el| {
                                el.child(div().text_color(rgb(0x8b90a0)).child("选择图片或按 Ctrl+V 粘贴"))
                            }),
                    ),
            )
            .child(
                div()
                    .w(px(360.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_5()
                    .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child("图片转 CSV / Excel"))
                    .child(
                        div().flex().gap_2().child(
                            button("选择图片", !self.busy, cx, |this, cx| this.choose_image(cx)),
                        ).child(
                            button("粘贴图片", !self.busy, cx, |this, cx| this.paste_image(cx)),
                        ),
                    )
                    .child(
                        div().flex().gap_2().child(
                            toggle_button(
                                if self.format == OutputFormat::Csv { "✓ CSV" } else { "○ CSV" },
                                self.format == OutputFormat::Csv,
                                cx,
                                |this, cx| { this.format = OutputFormat::Csv; cx.notify(); },
                            ),
                        ).child(
                            toggle_button(
                                if self.format == OutputFormat::Xlsx { "✓ Excel (.xlsx)" } else { "○ Excel (.xlsx)" },
                                self.format == OutputFormat::Xlsx,
                                cx,
                                |this, cx| { this.format = OutputFormat::Xlsx; cx.notify(); },
                            ),
                        ),
                    )
                    .child(
                        button("设置工作目录", !self.busy, cx, |this, cx| this.set_workdir(cx)),
                    )
                    .child(
                        div().text_sm().text_color(rgb(0x9aa1b2)).child(
                            format!("工作目录：{}", workdir.display()),
                        ),
                    )
                    .child(
                        button(if self.busy { "转换中…" } else { "开始转换" }, ready, cx, |this, cx| this.start_convert(cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .p_3()
                            .rounded_md()
                            .bg(rgb(0x20232b))
                            .text_sm()
                            .child(status),
                    )
                    .when_some(output, |el, path| {
                        el.child(
                            button("打开输出文件", true, cx, move |_, cx| {
                                cx.open_with_system(&path);
                            }),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_png_and_rejects_garbage() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 2, image::Rgb([255, 255, 255]))
            .write_to(&mut bytes, DynImageFormat::Png)
            .unwrap();
        let loaded = loaded_image(bytes.into_inner(), ImageFormat::Png, "png", "test.png".into()).unwrap();
        assert_eq!(loaded.hint, "pasted.png");
        assert!(loaded_image(b"not an image".to_vec(), ImageFormat::Png, "png", "bad.png".into()).is_err());
        assert!(image_format_from_path(Path::new("a.gif")).is_err());
    }

    #[test]
    fn output_filename_is_readable_and_unique() {
        let dir = std::env::temp_dir().join("image2csv_filename_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = output_filename("a/b:c.png", OutputFormat::Csv, &dir);
        let name = first.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("a_b_c_表格_"));
        assert!(name.ends_with(".csv"));
        assert!(!name.contains('/') && !name.contains(':'));
        std::fs::write(&first, "").unwrap();
        let second = output_filename("a/b:c.png", OutputFormat::Csv, &dir);
        assert_ne!(first, second);
        assert!(output_filename("剪贴板图片", OutputFormat::Xlsx, &dir)
            .file_name().unwrap().to_str().unwrap().ends_with(".xlsx"));
        std::fs::remove_dir_all(dir).ok();
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let state = cx.new(AppState::new);
        let handle = state.downgrade();

        cx.bind_keys([
            KeyBinding::load("secondary-o", Box::new(ChooseImage), None, false, None, cx).unwrap(),
            KeyBinding::load("secondary-v", Box::new(PasteImage), None, false, None, cx).unwrap(),
            KeyBinding::load("secondary-enter", Box::new(StartConvert), None, false, None, cx).unwrap(),
        ]);
        let open_handle = handle.clone();
        cx.on_action(move |_: &ChooseImage, cx| {
            open_handle.update(cx, |view, cx| view.choose_image(cx)).ok();
        });
        let paste_handle = handle.clone();
        cx.on_action(move |_: &PasteImage, cx| {
            paste_handle.update(cx, |view, cx| view.paste_image(cx)).ok();
        });
        cx.on_action(move |_: &StartConvert, cx| {
            handle.update(cx, |view, cx| view.start_convert(cx)).ok();
        });

        let bounds = Bounds::centered(None, size(px(1100.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("图片转 CSV / Excel".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = state.clone();
                window.focus(&view.focus_handle(cx), cx);
                view
            },
        ).detach_and_log_err(cx);
        cx.activate(true);
    });
}
