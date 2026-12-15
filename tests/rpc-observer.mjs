export default function observeComputerTools(pi) {
  pi.on("session_start", (_event, ctx) => {
    ctx.ui.notify(JSON.stringify({
      active: pi.getActiveTools(),
      registered: pi.getAllTools().map(tool => tool.name),
    }));
    // RPC starts reading UI responses only after session_start returns.
    void (async () => {
      const approved = await ctx.ui.confirm("Approve", "RPC probe");
      const cancelled = await ctx.ui.confirm("Cancel", "RPC probe");
      ctx.ui.notify(JSON.stringify({ approved, cancelled }));
    })();
  });
}
