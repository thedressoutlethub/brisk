# Connect Brisk to thedressoutletgroup.slack.com
1. Go to https://api.slack.com/apps → **Create New App** → **From a manifest** → pick the
   *thedressoutletgroup* workspace → paste `slack/manifest.yaml` → Create.
2. **Basic Information → App-Level Tokens → Generate** with scope `connections:write`. Copy the `xapp-…` token.
3. **Install App → Install to Workspace** (an admin may need to approve). Copy the **User OAuth Token** (`xoxp-…`).
4. Enter both tokens in Brisk's first-run screen. They're stored in Windows Credential Manager, never in files.
Never paste tokens into chat or commit them.
