#[cfg(target_os = "macos")]
pub fn show(title: &str, body: &str, _app_id: &str) {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter,
    };

    // OS: the notification centre raises an exception in a process without a bundle https://developer.apple.com/documentation/usernotifications/unusernotificationcenter/current()
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let (title, body) = (title.to_owned(), body.to_owned());
    let ready = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        if !granted.as_bool() {
            tracing::info!("system notifications are not allowed");
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str("notice"),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, None);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &ready);
}

#[cfg(windows)]
pub fn show(title: &str, body: &str, app_id: &str) {
    let toast = || -> windows::core::Result<()> {
        use windows::core::HSTRING;
        use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastTemplateType};
        let xml = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;
        let lines = xml.GetElementsByTagName(&HSTRING::from("text"))?;
        for (i, text) in [title, body].into_iter().enumerate() {
            let node = xml.CreateTextNode(&HSTRING::from(text))?;
            lines.Item(i as u32)?.AppendChild(&node)?;
        }
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?
            .Show(&ToastNotification::CreateToastNotification(&xml)?)
    };
    if let Err(e) = toast() {
        tracing::warn!(%e, "system notification not shown");
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show(_title: &str, _body: &str, _app_id: &str) {}
