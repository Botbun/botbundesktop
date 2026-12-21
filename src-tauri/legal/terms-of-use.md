# BotBun Terms of Use
*Terms for first-run acceptance • Version 3.1 • Effective date: 13 December 2026*
*BOTBUN  •  CHART AGENTS FOR HYPERLIQUID  •  RUNS ON YOUR COMPUTER*
These Terms govern your download, installation and use of BotBun ("BotBun" or the "App"), the desktop application for building trading agents on the Hyperliquid network, together with its official releases, documentation and support. "We" and "us" mean BotBun's developers and distributors.
You accept these Terms by selecting "I Agree & Continue" when the App asks you. The App cannot be used until you do. If you do not agree, do not use the App. You must be at least 18 years old, and of the age of majority where you live, to use BotBun.

## 1. What BotBun Is
BotBun lets you build trading rules ("agents"), check them against Hyperliquid market data, and run them on your own computer. It has three modes:
- Paper: simulated balances and orders. No real orders are sent.
- Testnet: test orders on Hyperliquid's separate test network, using test funds.
- Mainnet: real orders with real money on Hyperliquid.
Paper and testnet results can differ substantially from mainnet results.
BotBun is independent software. It is not made, operated or endorsed by Hyperliquid Corp., the Hyperliquid Foundation or any Hyperliquid entity. The name "Hyperliquid" is used only to identify the network the App works with. BotBun is not a bank, broker, exchange, investment adviser, portfolio manager, custodian or financial institution.

## 2. Your Wallet and the Agent Wallet
You connect your own wallet. So that agents can trade without asking you to sign every order, BotBun creates an Agent Wallet: a separate key, kept on your computer, that you authorize on Hyperliquid by signing with your own wallet.
- The Agent Wallet can place and cancel orders on your Hyperliquid account, and those orders can lose the money in that account.
- Hyperliquid, not BotBun, decides what an agent key is permitted to do, and those permissions may change. BotBun uses it only to place orders (including TWAP orders), cancel orders and TWAP orders, and change leverage. It never uses it to transfer or withdraw funds.
- We never receive your seed phrase, your wallet's private key or the Agent Wallet key, and we do not hold your funds.
- Keep your computer secure. Anyone who controls your computer or Windows account may be able to use the Agent Wallet.
- You can replace or revoke the Agent Wallet at any time, in the App or on Hyperliquid. Revoking it does not cancel orders already on Hyperliquid and does not close open positions.

## 3. Your Rules and Automation
You choose the markets, conditions, order sizes, leverage, stop-losses, take-profits and limits. While an agent is running, BotBun may send orders whenever your conditions are met, without asking you again. The rules, presets, examples and AI suggestions in the App are tools for setting up your own instructions. They are not personal investment advice and do not promise any result.

## 4. Trading Risk
Trading perpetual futures and other digital assets involves substantial risk, and you may lose all the money you trade with.
- Leverage can lead to rapid liquidation and the loss of all the margin backing a position.
- Funding payments, fees, price gaps, slippage, delayed or incorrect data, partial fills, software defects, internet or security-software problems, and Hyperliquid outages can change results or prevent an order, stop-loss or cancellation from going through.
- Stop-losses, take-profits and the App's own limits may not execute as intended.
- Pausing an agent, closing the App, shutting down your computer, uninstalling the App or revoking the Agent Wallet does not cancel orders already accepted by Hyperliquid and does not close open positions. Check and manage your positions directly on Hyperliquid whenever the App cannot.
- If the App cannot confirm whether an order went through, check the order's status before sending it again.
Only trade with money you can afford to lose. No indicator, rule, backtest, paper result, AI output or past performance guarantees future results.

## 5. AI Features
BotBun can use a local AI model on your computer or an external AI provider that you choose. AI output can be wrong, incomplete or out of date. There are two different AI features:
- AI drafting: the AI turns your description into suggested rules. Nothing runs until you review the rules, change them if you wish, and start the agent yourself. Once started, the agent follows your approved rules, not the AI.
- AI trader: an agent type you must choose and start yourself. While it runs, the AI decides which of your chosen coins to trade, in which direction, and with which stop-loss and take-profit, and it may tighten stops or close its trades. It cannot exceed the size, leverage, maximum loss per trade and other limits you set, but within them the trading decisions are the AI's, not rules you wrote, and they can lose money. Try it on paper first.

## 6. Where Live Trading Is Not Allowed
This is BotBun's own policy. Before your first testnet or mainnet order, the App asks you to confirm it separately on the Account page; accepting these Terms is not that confirmation, and live trading stays off until you give it. Paper trading needs no confirmation.
You must not use testnet or mainnet trading if you live in, are located in, or trade for a company incorporated or registered in any of the following places, and you must not use it if you are a citizen of any of the sanctioned territories listed below, wherever you live:
- United States of America
- Ontario, Canada
- Cuba
- Iran
- North Korea (DPRK)
- the Crimea region of Ukraine
- the so-called Donetsk People's Republic and Luhansk People's Republic regions of Ukraine
- any other country or territory subject to applicable economic or trade sanctions or export-control laws.
This list is modelled on the restrictions in Hyperliquid's Terms of Use for its own website (section 1.6, last updated 15 June 2026), which name the United States of America and Ontario, Canada and also exclude sanctioned jurisdictions and their citizens. Hyperliquid's terms govern its website; BotBun applies this list to its own live-trading features.
- You must not use a VPN, a proxy or any other method to hide your location, and you must not give false information about where you live or your citizenship.
- If your situation changes, stop opening new trades, and close or manage existing positions through a lawful way of accessing Hyperliquid.
- You alone are responsible for making sure that leveraged and derivatives trading is lawful where you are, even if your country is not listed.
Paper trading is not affected by this section. If you withdraw your confirmation, live trading is turned off again; closing positions and cancelling orders always remain possible.

## 7. Fees
BotBun charges a fee on the live orders it places for you. On Hyperliquid this is called a builder fee.
- Perpetual futures: 0.04% of the filled value of each fill.
- Spot: 0.4% of the filled value of each sell fill. Hyperliquid charges builder fees on spot sells only, so spot buys pay none.
The fee applies to orders the App places on testnet and on mainnet, whether an agent opened the trade or you used the Trade button. It applies to opening and closing fills alike, including partial fills, stop-loss and take-profit fills, and positions you close from the App. Unfilled orders pay nothing. TWAP orders and paper trading carry no fee. Testnet fees are paid in test funds, which have no value.
The fee goes to the wallet 0x5FF9264c8D00931CC601815c77778D08E4a0dF10, which belongs to BotBun's developers. Hyperliquid takes it from each fill, in addition to Hyperliquid's own trading fees, and pays it to that wallet. BotBun never holds your funds.
Before the App opens a live trade on a network, you approve the fee once on that network with your own wallet, up to a maximum rate of 0.4% (the spot rate; perpetual orders pay 0.04%). Until you approve it, the App opens no new live trades on that network. Closing positions and cancelling orders still work, and if Hyperliquid refuses the fee on an order that closes or protects a position, the App sends that order again without the fee. You can revoke the approval on Hyperliquid at any time. Fees already charged are not refunded. We will not raise these rates without a new version of these Terms that you accept.
Hyperliquid's own trading fees also apply and are charged by Hyperliquid. Funding payments on perpetual futures are exchanged between long and short traders: depending on the market, you may pay or receive funding.

## 8. Acceptable Use
Use BotBun lawfully and only with wallets and funds you control. Do not use it to manipulate markets, wash trade, spoof, defraud anyone, gain unauthorized access to any system, evade sanctions or eligibility restrictions, or get around Hyperliquid's rate limits or other usage limits.

## 9. Device and Local Security
BotBun keeps keys and data on your computer. A local design cannot protect against every compromised-device scenario: malware, keyloggers, remote-access tools or other software with enough access may compromise information on your computer. You are responsible for your computer's security.

## 10. Third-Party Services
BotBun connects to services that are not ours, including Hyperliquid, your wallet, market-data providers, a chart provider and any AI provider you choose. They have their own terms and privacy practices, and their availability is not under our control. Their presence in the App is not a guarantee or endorsement.

## 11. Taxes
You are responsible for determining, reporting and paying any taxes on your trading, and for keeping your own records.

## 12. Open-Source Licence
BotBun's source code is distributed under the MIT License, the full text of which is included with the App. That licence governs the rights granted in the code: you may use, copy, modify and redistribute it, including commercially, provided the copyright notice and licence text travel with it. The MIT License disclaims warranties and liability for the code itself. Third-party components keep their own licences. The BotBun name, logo and branding are not covered by the MIT License.

## 13. Experimental Features
Features marked beta, experimental, preview or similar may contain defects or change without notice. Do not rely on them for money you cannot afford to lose.

## 14. Updates and Official Releases
BotBun may change over time, including supported markets, features and security requirements. We may change or suspend features for security, legal, eligibility or technical reasons. If live trading is suspended, manage your existing orders and positions directly on Hyperliquid. Obtain the App only from its official release page and verify releases where verification information is provided. The App offers an update only when you check for one in Settings, and installs it only if its signature matches the key built into the App.

## 15. Disclaimer of Warranties
To the maximum extent permitted by applicable law, BotBun is provided "as is" and "as available". No warranty is given that it will be uninterrupted, error-free, secure, profitable or suitable for any trading strategy. Mandatory rights that cannot lawfully be excluded remain unaffected.

## 16. Limitation of Liability
Trading losses caused by market movements, the rules you choose, or failures of Hyperliquid or other third parties are outside our control. To the maximum extent permitted by applicable law, BotBun's developers, contributors and distributors are not liable for indirect, incidental, consequential, special or exemplary losses arising from use of the App, including loss of digital assets, profits, data or opportunities. Nothing in these Terms excludes or limits liability that applicable law does not permit to be excluded or limited, including liability for fraud.

## 17. Changes to These Terms
These Terms may be updated as BotBun changes. Material changes are described in the release notes, and you will be asked to review and accept the new version in the App before continuing to use the affected features.

## 18. Ending Use
You may stop using BotBun and uninstall it at any time. Your rights under these Terms may end if you seriously break them, subject to applicable law and the rights granted by the MIT License. Ending use does not cancel orders on Hyperliquid or reverse completed trades.

## 19. Official Resources
Releases, release notes and support are provided through BotBun's official release page. Report security issues privately through that page's security contact, not in public.
