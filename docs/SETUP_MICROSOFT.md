# Microsoft OneDrive / SharePoint sign-in setup

Downloaderr uses Microsoft Graph. Register it once in Microsoft Entra (free with any Microsoft account).

## 1. Register the app

1. Go to <https://entra.microsoft.com/> (or <https://portal.azure.com/>) and sign in.
2. **Identity → Applications → App registrations → New registration**.
3. Name: `Downloaderr`.
4. **Supported account types:** *Accounts in any organizational directory and personal Microsoft accounts* (covers OneDrive Personal, OneDrive for Business and SharePoint).
5. **Redirect URI:** platform **Public client/native (mobile & desktop)**, value `http://localhost`.
   Microsoft ignores the port for `localhost`, so Downloaderr can use a random free port.
6. **Register**, then copy the **Application (client) ID** from the Overview page.

## 2. Authentication settings

**Authentication → Advanced settings → Allow public client flows → Yes** → **Save**. No client secret is needed (Downloaderr uses PKCE).

## 3. API permissions

**API permissions → Add a permission → Microsoft Graph → Delegated permissions**, add:

- `Files.Read.All` — read files shared with the signed-in user
- `User.Read` — show which account is connected
- `offline_access` — stay signed in

Some work or school tenants require an administrator to **Grant admin consent** before users can sign in.

## 4. Give the client ID to Downloaderr

**Easiest – in the app:** click **Sign in** at the top right, paste the Application (client) ID into the Microsoft box and click **Save and turn on sign-in**. Then click **Sign in with Microsoft**.

**GitHub build:** add repository secrets (Settings → Secrets and variables → Actions):

| Secret name | Value |
|---|---|
| `DOWNLOADERR_MICROSOFT_CLIENT_ID` | Application (client) ID |
| `DOWNLOADERR_MICROSOFT_TENANT` | optional: `common` (default), `organizations`, `consumers`, or your tenant ID |

**Without rebuilding:** add `microsoftClientId` (and optionally `microsoftTenant`) to `credentials.json` in the app data folder (see `docs/SETUP_GOOGLE.md`, step 5B).

## Notes

- Microsoft Graph requires a signed-in account even for links shared with "Anyone"; use any Microsoft account that can open the link. For a work/school "Anyone" link, sign in with an account from that organisation if a personal account is refused.
- Downloads use Microsoft's short-lived pre-authenticated download URLs, refreshed automatically when they expire. Your access token is never sent to them.
