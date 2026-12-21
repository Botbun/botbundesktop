# BotBun Privacy & Local Data Policy
*Plain-language privacy policy for a desktop trading app • Version 2.2 • Effective date: 13 December 2026*
*BOTBUN  •  RUNS ON YOUR COMPUTER  •  NO BOTBUN ACCOUNT*
This Policy explains how BotBun handles information. BotBun runs on your computer and has no BotBun account or server that receives your trades. When the App needs a service such as Hyperliquid, it contacts that service directly, and that service handles the information under its own policies.

## 1. Local-First Principle
Your keys, agents, settings and trading records are kept on your computer. BotBun's developers do not receive them in normal operation.

## 2. What Stays on Your Computer
- The Agent Wallet key, encrypted with Windows Data Protection (DPAPI) under your current Windows user account. Normally only that account on this computer can decrypt it; Windows documents some exceptions, such as roaming profiles and administrator-managed recovery.
- Your connected wallet's public address, your agents and their rules, your limits and settings, your paper trades, and a local copy of account, order and trade information.
- A local network log that records when requests to Hyperliquid were made, how long they took and any error text. It never contains keys.
- A record of your acceptance of these documents: the versions, the date, and a fingerprint (hash) of the text you were shown.
Windows backups or copies of the App's data folder may include this information. Never send your private keys or recovery phrase to anyone, including anyone claiming to be BotBun support.

## 3. Hyperliquid
To show markets and run testnet or mainnet trading, the App sends requests directly to Hyperliquid's public API. Hyperliquid receives your IP address and connection details, your public account address, the account and market information requested, and orders signed by your Agent Wallet. Trades on Hyperliquid are recorded publicly and can be seen by anyone; resetting the App cannot erase them. Orders the App places carry BotBun's fee (see the Terms of Use, section 7), so Hyperliquid records which accounts paid that fee and how much, and the owner of the fee wallet, BotBun's developers, can see this. Hyperliquid's own policies govern its handling of this information.

## 4. Your Wallet
When you connect a wallet or authorize the Agent Wallet, the approval request is shown in the wallet you choose (for example a browser-extension wallet). Your wallet provider's policies apply.

## 5. Market and Chart Providers
- When a rule uses a whole-market chart (TOTAL, TOTAL2, BTC.D or USDT.D), the App asks CoinGecko for public coin supply figures. CoinGecko receives your IP address and that request; no wallet information is sent.
- When you open a TradingView chart, the TradingView widget loads from TradingView and receives your IP address and the chart you view, under TradingView's own policy.

## 6. AI Providers
If you choose an external AI provider (such as ChatGPT, Claude, Gemini or OpenRouter), the question and the market information needed to answer it are sent directly to that provider using your own key, under that provider's terms. If you use the local model, AI processing stays on your computer.

## 7. No Sale of Personal Data
BotBun's developers do not sell personal data and do not use advertising.

## 8. Telemetry
BotBun has no analytics, tracking or automatic crash reporting. If optional diagnostics are added in future, the App will explain what is sent and ask before anything is sent.

## 9. Update Checks
BotBun does not check for updates by itself. An update check runs only when you ask for it, by pressing Check for updates in Settings. The check, and the download if you choose to install an update, go to the official release page on GitHub, which can see network-level information such as your IP address under GitHub's own privacy practices. No account, wallet address, trading activity or usage data is sent. An update is installed only if its signature matches the key built into the App.

## 10. Live-Trading Eligibility
Before your first testnet or mainnet order, the App asks you, separately from accepting these documents, to confirm that you are not in or connected to a place where live trading is not allowed (see the Terms of Use, section 6). The App records only the version of the list you confirmed, when you confirmed it, and a fingerprint (hash) of the text you were shown. You can withdraw the confirmation on the Account page at any time. It does not ask for, store or send your country, and it does not look up your location.

## 11. Support
If you contact support, we receive only what you choose to send: your contact details, your messages and any file you attach. Check any file and remove private information before sending it. Support messages are used only to answer you and fix problems, and are deleted once the matter is resolved, unless the law requires us to keep them longer.

## 12. Local Data Deletion
You can delete BotBun's local data by uninstalling the App and deleting its data folder (%APPDATA%\app.botbun.desktop). Before you do, revoke the Agent Wallet on Hyperliquid and close any positions you no longer want, because deleting local data does neither.

## 13. Security
The Agent Wallet key is encrypted on your computer, and orders are signed on your computer. No method of storage is completely secure; keep Windows, your wallet and your security software up to date.

## 14. Children
BotBun is not intended for anyone under 18 or under the age of majority where they live.

## 15. Your Rights
Depending on where you live, you may have rights over personal data that BotBun's developers hold, such as access, correction or deletion, and the right to complain to a data-protection authority. Because the App keeps your data on your computer, most of it is under your direct control. For data held because you contacted support, use the support channel on the official release page.

## 16. Changes to this Policy
This Policy may be updated as BotBun changes. Material changes are described in the release notes, and you will be asked to review the new version in the App.

## 17. Third-Party Policies
Hyperliquid, your wallet provider, CoinGecko, TradingView, AI providers and the release host each have their own terms and privacy policies, which apply to the information they receive.
