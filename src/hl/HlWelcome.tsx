// BotBun's first screen on a new install. It replaces the setup wizard
// inherited from the swap app (password, EVM wallet, chain endpoint, limits,
// AI), none of which BotBun needs before you can look around: everything
// starts on paper, and the wallet, limits and live-trading confirmation are
// done later on the Account page, when you want to go live.
import "./hl.css";
import botbunLogo from "../assets/botbun-logo.png";

export default function HlWelcome({ onStart }: { onStart: () => void }) {
  return (
    <div className="hl-welcome">
      <div className="hl-welcome-brand">
        <img src={botbunLogo} alt="" width={64} height={64} style={{ objectFit: "contain" }} />
        <div>
          <b className="bb-word">BOT<span>BUN</span></b>
          <small>Chart agents for Hyperliquid</small>
        </div>
      </div>

      <h1>Build trading agents for Hyperliquid perps.</h1>
      <ul className="hl-welcome-points">
        <li><b>Your rules or your AI.</b> Build an agent from chart rules, or describe an idea to the AI trader and give it a loss limit.</li>
        <li><b>Paper first.</b> Every agent starts with simulated money. Nothing real happens until you switch an agent to testnet or mainnet.</li>
        <li><b>Your keys stay here.</b> Live trading uses an Agent Wallet you approve from your own wallet. It can trade, but it cannot withdraw.</li>
      </ul>

      <div className="hl-welcome-next">
        <span>What happens next</span>
        <ol>
          <li>Read and accept the Terms of Use and Privacy Policy, then set an app password.</li>
          <li>Try agents on paper. No wallet needed.</li>
          <li>When you want to trade for real: on the Account page, connect your wallet, set your limits and confirm where live trading is allowed.</li>
        </ol>
      </div>

      <button className="mc-btn primary hl-welcome-go" onClick={onStart}>Get started</button>
      <p className="hl-welcome-fine">Trading perpetual futures with leverage can lose all the money you put in. BotBun is independent software, not affiliated with Hyperliquid.</p>
    </div>
  );
}
