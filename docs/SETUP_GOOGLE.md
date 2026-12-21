# Google Drive sign-in setup

Downloaderr uses the official Google Drive API. You register Downloaderr once in your own Google Cloud project; this takes about 10 minutes and is free.

## 1. Create a project and enable the Drive API

1. Go to <https://console.cloud.google.com/> and sign in.
2. Project picker (top bar) → **New project** → name it `Downloaderr` → **Create**, then select it.
3. **APIs & Services → Library** → search **Google Drive API** → **Enable**.

## 2. Configure the consent screen (Google Auth Platform)

1. **APIs & Services → OAuth consent screen** (shown as **Google Auth Platform**) → **Get started**.
2. App name `Downloaderr`, your email as support email → **Next**.
3. **Audience**:
   - Personal Gmail account → **External**.
   - Google Workspace organisation using it internally → **Internal** (recommended: no 7-day token expiry and no verification).
4. Contact email → **Next** → accept the policy → **Create**.
5. **Data access → Add or remove scopes** → add `https://www.googleapis.com/auth/drive.readonly` → **Update** → **Save**.
   This read-only scope is needed to open files shared with you by link.
6. If you chose **External**: **Audience → Test users → Add users** and add every Google account that will sign in (up to 100).

> **About "Testing" mode:** for External apps that stay in Testing, Google expires the sign-in after 7 days, so Downloaderr will ask you to reconnect weekly. Publishing an app that uses `drive.readonly` to the general public requires Google's verification and a security assessment. For personal or team use, Testing (or an Internal Workspace app) is the practical choice.

## 3. Create the desktop client

1. **Clients → Create client**.
2. Application type **Desktop app**, name `Downloaderr Desktop` → **Create**.
3. Copy the **Client ID** and **Client secret**. Desktop "secrets" aren't truly secret (Google says so); Downloaderr also uses PKCE and a one-time local redirect (`http://127.0.0.1:<random port>`), so no redirect URI needs to be registered.

## 4. (Optional) API key for public links without signing in

1. **APIs & Services → Credentials → Create credentials → API key**.
2. **Edit API key → API restrictions → Restrict key → Google Drive API** → **Save**.
3. Copy the key. With it, "Anyone with the link" files and folders open without a Google account.

## 5. Give the values to Downloaderr

**Easiest – in the app:** click **Sign in** at the top right, paste the Client ID, Client secret and (optional) API key into the Google box, and click **Save and turn on sign-in**. They are used straight away and kept for next time; no rebuild or restart is needed.

**Option A – build them in (GitHub):** in your repository, **Settings → Secrets and variables → Actions → New repository secret**, and add:

| Secret name | Value |
|---|---|
| `DOWNLOADERR_GOOGLE_CLIENT_ID` | Client ID |
| `DOWNLOADERR_GOOGLE_CLIENT_SECRET` | Client secret |
| `DOWNLOADERR_GOOGLE_API_KEY` | API key (optional) |

Then run the **Build installers** workflow again.

**Option B – without rebuilding:** create a file named `credentials.json` (see `credentials.example.json`) in Downloaderr's data folder and restart the app:

- macOS: `~/Library/Application Support/com.downloaderr.desktop/credentials.json`
- Windows: `%APPDATA%\com.downloaderr.desktop\credentials.json`

Values in `credentials.json` take priority over built-in ones.

## Using it

Click **Sign in** at the top right → **Sign in with Google**. Your browser opens Google's own sign-in page; Downloaderr never sees your password. The refresh token is stored in the macOS Keychain or Windows Credential Manager. Disconnect any time from Settings.
