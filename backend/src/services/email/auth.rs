// Email - 認證相關（歡迎信、密碼重設、密碼變更）

use chrono::{DateTime, FixedOffset};

use super::{EmailService, RenderedEmail};
use crate::config::Config;
use crate::utils::html_escape::html_escape_minimal;

/// 密碼是經由哪一條路徑變更的。
///
/// 決定「密碼變更成功通知」裡「變更方式」那一行的文字。收信人靠這一行判斷
/// 這次變更是不是自己做的，所以三條路徑分開標示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordChangeKind {
    /// 使用者登入後自行變更（`PUT /me/password`）
    SelfChange,
    /// 透過忘記密碼信件中的重設連結（`POST /auth/reset-password`）
    TokenReset,
    /// 系統管理員代為重設（`PUT /users/{id}/password`）
    AdminReset,
}

impl PasswordChangeKind {
    /// 通知信上顯示的「變更方式」。
    fn label(self) -> &'static str {
        match self {
            Self::SelfChange => "登入後自行變更",
            Self::TokenReset => "透過「忘記密碼」信件中的重設連結",
            Self::AdminReset => "由系統管理員代為重設",
        }
    }

    /// 只有特定路徑才需要的補充說明（沒有就回空字串）。
    fn follow_up(self) -> &'static str {
        match self {
            // 管理員重設會把 `must_change_password` 設為 true。
            Self::AdminReset => "下次登入時，系統會要求您設定一組新密碼。",
            Self::SelfChange | Self::TokenReset => "",
        }
    }
}

impl EmailService {
    /// 寄送歡迎信給新用戶（含密碼重設連結，不含明文密碼）
    pub async fn send_welcome_email(
        config: &Config,
        to_email: &str,
        display_name: &str,
        reset_token: &str,
    ) -> anyhow::Result<()> {
        if !config.is_email_enabled() {
            tracing::info!("Email disabled, skipping welcome email to {}", to_email);
            return Ok(());
        }
        let smtp_host = config
            .smtp_host
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SMTP_HOST not configured"))?;
        let reset_url = format!("{}/reset-password?token={}", config.app_url, reset_token);

        let html_body = format!(
            r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <title>歡迎加入豬博士 iPig 系統</title>
</head>
<body style="margin: 0; padding: 0; background-color: #f1f5f9; font-family: 'Microsoft JhengHei', sans-serif;">
    <div style="padding: 40px 20px;">
        <div style="max-width: 600px; margin: 0 auto; background: white; border-radius: 16px; box-shadow: 0 4px 6px rgba(0,0,0,0.1);">
            <div style="background: linear-gradient(135deg, #1e40af 0%, #3b82f6 100%); color: white; padding: 32px 24px; text-align: center; border-radius: 16px 16px 0 0;">
                <h1 style="margin: 0; font-size: 24px;">🐷 歡迎加入豬博士 iPig 系統</h1>
                <p style="margin-top: 8px; font-size: 14px; opacity: 0.9;">您的帳號已成功開通</p>
            </div>
            <div style="padding: 32px 24px;">
                <p>親愛的 <strong>{display_name}</strong>，您好！</p>
                <p>您的豬博士 iPig 系統帳號已開通。</p>

                <div style="background: #ffffff; padding: 24px; border-radius: 12px; margin: 24px 0; border: 1px solid #cbd5e1; border-left: 4px solid #3b82f6;">
                    <p style="margin: 8px 0;"><span style="color: #64748b;">📧 帳號 (Email)</span><br><span style="font-weight: 700; color: #0f172a;">{to_email}</span></p>
                    <p style="margin: 16px 0; color: #64748b; font-size: 14px;">✨ 請點擊下方按鈕設定您的密碼</p>
                </div>

                <div style="background: #fffbeb; border-radius: 8px; padding: 16px; margin: 24px 0; border-left: 4px solid #f59e0b;">
                    <p style="margin: 0; color: #92400e; font-size: 14px;">⏰ 此連結將在 <strong>24 小時</strong>後失效，請儘速設定密碼。</p>
                </div>

                <div style="text-align: center; margin: 32px 0;">
                    <a href="{reset_url}" style="display: inline-block; background: linear-gradient(135deg, #1e40af 0%, #3b82f6 100%); color: #ffffff; padding: 14px 32px; text-decoration: none; border-radius: 8px; font-weight: 600;">設定我的密碼</a>
                </div>

                <div style="background: #f8fafc; border-radius: 8px; padding: 16px; margin-top: 24px; text-align: center; font-size: 14px; color: #64748b;">
                    如有任何問題，請聯繫工作人員<br>📞 電話：037-433789
                </div>
            </div>
            <div style="background: #f8fafc; padding: 24px; text-align: center; border-top: 1px solid #e2e8f0;">
                <p style="margin: 4px 0; font-size: 12px; color: #94a3b8;">此信件由系統自動發送，請勿直接回覆</p>
                <p style="margin: 4px 0; font-size: 12px; color: #64748b;">© 2026 豬博士動物科技有限公司</p>
            </div>
        </div>
    </div>
</body>
</html>"#,
            display_name = html_escape_minimal(display_name),
            to_email = html_escape_minimal(to_email),
            reset_url = reset_url,
        );

        let plain_body = format!(
            r#"歡迎加入豬博士 iPig 系統

親愛的 {display_name}，您好！

您的豬博士 iPig 系統帳號已開通。

📧 帳號（Email）：{to_email}

請點擊以下連結設定您的密碼：
{reset_url}

⏰ 此連結將在 24 小時後失效，請儘速設定密碼。

如有任何問題，請聯繫工作人員（電話：037-433789）。

此信件由系統自動發送，請勿直接回覆。
© 2026 豬博士動物科技有限公司"#,
            display_name = display_name,
            to_email = to_email,
            reset_url = reset_url,
        );

        Self::send_email(
            config,
            smtp_host,
            to_email,
            display_name,
            "🐷 歡迎加入豬博士 iPig 系統 - 請設定您的密碼",
            &plain_body,
            &html_body,
        )
        .await?;

        tracing::info!("Welcome email sent to {}", to_email);
        Ok(())
    }

    /// 寄送密碼重設信
    pub async fn send_password_reset_email(
        config: &Config,
        to_email: &str,
        display_name: &str,
        reset_token: &str,
    ) -> anyhow::Result<()> {
        if !config.is_email_enabled() {
            tracing::info!(
                "Email disabled, skipping password reset email to {}",
                to_email
            );
            return Ok(());
        }
        let smtp_host = config
            .smtp_host
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SMTP_HOST not configured"))?;
        let reset_url = format!("{}/reset-password?token={}", config.app_url, reset_token);

        let html_body = format!(
            r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <style>
        body {{ font-family: 'Microsoft JhengHei', Arial, sans-serif; line-height: 1.6; color: #333; }}
        .container {{ max-width: 600px; margin: 0 auto; padding: 20px; }}
        .header {{ background: #dc2626; color: white; padding: 20px; text-align: center; border-radius: 8px 8px 0 0; }}
        .content {{ background: #f8fafc; padding: 30px; border: 1px solid #e2e8f0; }}
        .info-box {{ background: white; padding: 20px; border-radius: 8px; margin: 20px 0; border-left: 4px solid #dc2626; }}
        .button {{ display: inline-block; background: #dc2626; color: white; padding: 12px 30px; text-decoration: none; border-radius: 6px; margin: 20px 0; }}
        .footer {{ text-align: center; padding: 20px; color: #64748b; font-size: 12px; }}
        .warning {{ color: #dc2626; font-weight: bold; }}
    </style>
</head>
<body>
    <div class="container">
        <div class="header">
            <div style="text-align: center; margin-bottom: 15px;">
                <img src="cid:logo" alt="iPig System" style="height: 50px; width: auto; background: white; padding: 5px; border-radius: 5px;">
            </div>
            <h1 style="color: #ffffff;">🔑 密碼重設通知</h1>
        </div>
        <div class="content">
            <p>親愛的 <strong>{display_name}</strong>，您好！</p>
            <p>我們收到您重設密碼的請求。請點擊下方按鈕重設您的密碼：</p>
            <center><a href="{reset_url}" class="button">重設密碼</a></center>
            <div class="info-box">
                <p class="warning">⚠️ 此連結將於 1 小時後失效。</p>
                <p>如果您沒有發起此請求，請忽略此信件，您的帳號密碼不會被變更。</p>
            </div>
            <p>如有任何問題，請聯繫工作人員（電話：037-433789）。</p>
        </div>
        <div class="footer">
            <p>此信件由系統自動發送，請勿直接回覆。</p>
            <p>© 2026 豬博士動物科技有限公司</p>
        </div>
    </div>
</body>
</html>"#,
            display_name = html_escape_minimal(display_name),
            reset_url = reset_url,
        );

        let plain_body = format!(
            r#"密碼重設通知

親愛的 {display_name}，您好！

我們收到您重設密碼的請求。請點擊以下連結重設您的密碼：

{reset_url}

⚠️ 此連結將於 1 小時後失效。
如果您沒有發起此請求，請忽略此信件，您的帳號密碼不會被變更。

如有任何問題，請聯繫工作人員（電話：037-433789）。

此信件由系統自動發送，請勿直接回覆。
© 2026 豬博士動物科技有限公司"#,
            display_name = display_name,
            reset_url = reset_url,
        );

        Self::send_email(
            config,
            smtp_host,
            to_email,
            display_name,
            "🔑 豬博士 iPig 系統 - 密碼重設通知",
            &plain_body,
            &html_body,
        )
        .await?;

        tracing::info!("Password reset email sent to {}", to_email);
        Ok(())
    }

    /// Render 密碼變更成功通知（純函式，不碰 SMTP）。
    ///
    /// `display_name` 來自使用者可編輯的個人資料，插入 HTML 前一律 escape；
    /// 純文字版不需要。`changed_at` 由呼叫端傳入（台灣時間），讓輸出可測。
    pub fn render_password_changed_email(
        display_name: &str,
        kind: PasswordChangeKind,
        changed_at: DateTime<FixedOffset>,
    ) -> RenderedEmail {
        let changed_at = changed_at.format("%Y-%m-%d %H:%M").to_string();
        let follow_up = kind.follow_up();
        let follow_up_html = if follow_up.is_empty() {
            String::new()
        } else {
            format!("\n            <p>{follow_up}</p>")
        };
        let follow_up_plain = if follow_up.is_empty() {
            String::new()
        } else {
            format!("\n\n{follow_up}")
        };

        let html_body = format!(
            r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <style>
        body {{ font-family: 'Microsoft JhengHei', Arial, sans-serif; line-height: 1.6; color: #333; }}
        .container {{ max-width: 600px; margin: 0 auto; padding: 20px; }}
        .header {{ background: #16a34a; color: white; padding: 20px; text-align: center; border-radius: 8px 8px 0 0; }}
        .content {{ background: #f8fafc; padding: 30px; border: 1px solid #e2e8f0; }}
        .footer {{ text-align: center; padding: 20px; color: #64748b; font-size: 12px; }}
        .detail {{ background: #ffffff; border: 1px solid #e2e8f0; border-radius: 6px; padding: 12px 16px; }}
        .warning {{ color: #dc2626; font-weight: bold; }}
    </style>
</head>
<body>
    <div class="container">
        <div class="header">
            <div style="text-align: center; margin-bottom: 15px;">
                <img src="cid:logo" alt="iPig System" style="height: 50px; width: auto; background: white; padding: 5px; border-radius: 5px;">
            </div>
            <h1 style="color: #ffffff;">✅ 密碼變更成功</h1>
        </div>
        <div class="content">
            <p>親愛的 <strong>{display_name}</strong>，您好！</p>
            <p>您的豬博士 iPig 系統密碼已成功變更。</p>
            <p class="detail">變更時間：{changed_at}（台灣時間）<br>變更方式：{kind_label}</p>{follow_up_html}
            <p class="warning">⚠️ 如果這不是您本人的操作，請立即聯繫系統管理員。</p>
            <p>如有任何問題，請聯繫工作人員（電話：037-433789）。</p>
        </div>
        <div class="footer">
            <p>此信件由系統自動發送，請勿直接回覆。</p>
            <p>© 2026 豬博士動物科技有限公司</p>
        </div>
    </div>
</body>
</html>"#,
            display_name = html_escape_minimal(display_name),
            changed_at = changed_at,
            kind_label = kind.label(),
            follow_up_html = follow_up_html,
        );

        let plain_body = format!(
            r#"密碼變更成功

親愛的 {display_name}，您好！

您的豬博士 iPig 系統密碼已成功變更。

變更時間：{changed_at}（台灣時間）
變更方式：{kind_label}{follow_up_plain}

⚠️ 如果這不是您本人的操作，請立即聯繫系統管理員。

如有任何問題，請聯繫工作人員（電話：037-433789）。

此信件由系統自動發送，請勿直接回覆。
© 2026 豬博士動物科技有限公司"#,
            display_name = display_name,
            changed_at = changed_at,
            kind_label = kind.label(),
            follow_up_plain = follow_up_plain,
        );

        RenderedEmail {
            subject: "✅ 豬博士 iPig 系統 - 密碼變更成功".to_string(),
            plain_body,
            html_body,
        }
    }

    /// 寄送密碼變更成功通知
    ///
    /// 三條密碼變更路徑（自行變更／重設連結／管理員重設）在變更 commit 之後呼叫。
    /// 這封信是帳號被盜用時使用者唯一的被動警訊，所以不提供關閉選項。
    pub async fn send_password_changed_email(
        config: &Config,
        to_email: &str,
        display_name: &str,
        kind: PasswordChangeKind,
    ) -> anyhow::Result<()> {
        if !config.is_email_enabled() {
            tracing::info!(
                "Email disabled, skipping password changed email to {}",
                to_email
            );
            return Ok(());
        }
        let smtp_host = config
            .smtp_host
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("SMTP_HOST not configured"))?;
        let rendered =
            Self::render_password_changed_email(display_name, kind, crate::time::now_taiwan());

        Self::send_email(
            config,
            smtp_host,
            to_email,
            display_name,
            &rendered.subject,
            &rendered.plain_body,
            &rendered.html_body,
        )
        .await?;

        tracing::info!("Password changed email sent to {}", to_email);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn fixed_time() -> DateTime<FixedOffset> {
        crate::time::taiwan_offset()
            .with_ymd_and_hms(2026, 12, 24, 9, 5, 0)
            .single()
            .expect("valid fixed time")
    }

    #[test]
    fn password_changed_email_escapes_display_name_in_html_only() {
        let rendered = EmailService::render_password_changed_email(
            "<img src=x onerror=alert(1)>",
            PasswordChangeKind::SelfChange,
            fixed_time(),
        );

        assert!(
            !rendered.html_body.contains("<img src=x"),
            "display_name 必須 escape 後才進 HTML"
        );
        assert!(rendered
            .html_body
            .contains("&lt;img src=x onerror=alert(1)&gt;"));
        // 純文字版不是 HTML，原樣呈現
        assert!(rendered.plain_body.contains("<img src=x onerror=alert(1)>"));
    }

    #[test]
    fn password_changed_email_states_time_and_method() {
        let cases = [
            (PasswordChangeKind::SelfChange, "登入後自行變更"),
            (
                PasswordChangeKind::TokenReset,
                "透過「忘記密碼」信件中的重設連結",
            ),
            (PasswordChangeKind::AdminReset, "由系統管理員代為重設"),
        ];
        for (kind, label) in cases {
            let rendered =
                EmailService::render_password_changed_email("測試使用者", kind, fixed_time());
            for body in [&rendered.html_body, &rendered.plain_body] {
                assert!(
                    body.contains("2026-12-24 09:05（台灣時間）"),
                    "{kind:?} 應標示變更時間"
                );
                assert!(body.contains(label), "{kind:?} 應標示變更方式");
                assert!(body.contains("如果這不是您本人的操作"));
            }
        }
    }

    #[test]
    fn password_changed_email_tells_admin_reset_users_about_forced_change() {
        let follow_up = "下次登入時，系統會要求您設定一組新密碼。";

        let admin = EmailService::render_password_changed_email(
            "測試使用者",
            PasswordChangeKind::AdminReset,
            fixed_time(),
        );
        assert!(admin.html_body.contains(follow_up));
        assert!(admin.plain_body.contains(follow_up));

        for kind in [
            PasswordChangeKind::SelfChange,
            PasswordChangeKind::TokenReset,
        ] {
            let other =
                EmailService::render_password_changed_email("測試使用者", kind, fixed_time());
            assert!(!other.html_body.contains(follow_up));
            assert!(!other.plain_body.contains(follow_up));
        }
    }
}
