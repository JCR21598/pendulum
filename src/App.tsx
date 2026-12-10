import { type Platform, PlatformProvider } from "./platform";
import { Workspace } from "./workspace/Workspace";

export function App({ platform }: { platform: Platform }) {
  return (
    <PlatformProvider platform={platform}>
      <Workspace />
    </PlatformProvider>
  );
}
