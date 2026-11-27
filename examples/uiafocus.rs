use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};

fn main() {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok();
    let auto: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL) }.expect("UIA");
    let el = unsafe { auto.GetFocusedElement() }.expect("focus");
    let name = unsafe { el.CurrentName() }.unwrap_or_default();
    println!("focused: '{name}' type={:?}", unsafe {
        el.CurrentControlType()
    });
}
