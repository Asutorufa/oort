import { useEffect, useState } from "react";
import { avatarPacks } from "../../api/avatarPack";
import type { Preset } from "../../api/types";
import type { Clip, PackManifest } from "../../lib/avatarPack";
import { BotAvatar } from "./BotAvatar";
import { BotStage } from "./BotStage";

/** Packs by bot and version: the files of a version never change. */
const known = new Map<string, Promise<PackManifest | null>>();

function manifestOf(id: string, version: string) {
  const key = `${id}|${version}`;
  let found = known.get(key);
  if (!found) {
    found = avatarPacks.manifest(id);
    known.set(key, found);
    // One that could not be read is asked for again next time.
    found.then(
      (m) => m ?? known.delete(key),
      () => known.delete(key),
    );
  }
  return found;
}

/** A bot that shows its animated pack (#328), in the size given; its plain avatar when the pack cannot be shown. */
export function BotFigure({ bot, clip, size, round }: { bot: Pick<Preset, "id" | "name" | "display_name" | "avatar_kind" | "avatar_ref"> & { avatar_pack_version: string }; clip: Clip | null; size: number; round?: boolean }) {
  const { id, avatar_pack_version: version } = bot;
  const [pack, setPack] = useState<{ version: string; manifest: PackManifest } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    manifestOf(id, version).then(
      (manifest) => !gone && setPack(manifest && { version, manifest }),
      () => {}, // the still picture stays
    );
    return () => {
      gone = true;
    };
  }, [id, version]);
  if (failed === version) return <BotAvatar bot={bot} size={size} />;
  return <BotStage id={id} version={version} manifest={pack?.version === version ? pack.manifest : null} clip={clip} size={size} round={round} onFail={() => setFailed(version)} />;
}

/** Whether a bot shows an animated pack now. */
export const hasPack = <B extends { avatar_pack_version?: string | null }>(bot: B | null | undefined): bot is B & { avatar_pack_version: string } => !!bot?.avatar_pack_version;
