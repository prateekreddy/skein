// A repo's GitHub identity and its tracker, asked on its page when skein could not settle them
// itself (SKEIN-1751, `docs/designs/move-a-repo.md` "On the target"). A repo moved here from another
// machine is given the one identity here that reaches it and the connection here for the gateway it
// was tracked at (`gitgate::identity_on_arrival`, `volume::repo::row_for_here`); otherwise its record
// keeps the question, and these say what the page asks.

// The identity a repo on GitHub with none is asked to pick, from its record as `GET /api/repos`
// gives it and `ids`, `GET /api/fleet/git-grants`'s `identities`. `null` for a repo that has one, or
// that lives only on this machine (whose page has its own row, `repoLocalIdentity`). Otherwise
// `{ says, choices }`: the record's own sentence (`Repo::identity_note`), and the identities to pick
// from, those that each reach it first when skein found more than one (`identity_candidates`).
// `null` too for a repo the owner set to no identity (`Repo::no_identity`, SKEIN-2031): it is
// answered. `stops` is what its boxes go without until then.
export function repoIdentityAsk(rec, ids) {
  if (!rec || rec.machine_only || rec.identity || rec.no_identity) return null;
  const all = (ids || []).map(i => ({ id: i.id, label: (i.name || "").trim() || i.id }));
  const reach = rec.identity_candidates || [];
  const choices = reach.length > 1
    ? [...all.filter(c => reach.includes(c.id)), ...all.filter(c => !reach.includes(c.id))]
    : all;
  const says = (rec.identity_note || "").trim()
    || `No GitHub identity is chosen for ${rec.id}.`;
  return {
    says,
    stops: "Until you choose, its boxes get no GitHub token: no push, no gh and no private repos. Choose No identity if they need no GitHub access.",
    choices,
    none: !all.length ? "You have no GitHub identity yet. Add one under Settings → GitHub identities." : "",
  };
}

// The tracker a repo moved here was tracked with on the machine it left, when no connection here
// was for that gateway at the import (`Repo::tracker_gateway`), and `connections`, `GET /api/sync`'s.
// `null` once it has a connection or kept no gateway. Otherwise `{ says, use }`: `use` is a
// connection added here since, for the same gateway, to choose with one press; with none, `says`
// sends the owner to add one.
export function repoTrackerOffer(rec, connections) {
  if (!rec || rec.sync_connection || !rec.tracker_gateway) return null;
  const gateway = rec.tracker_gateway;
  const bare = u => String(u || "").replace(/\/+$/, "");
  const c = (connections || []).find(x => bare(x.gateway_url) === bare(gateway));
  if (c) {
    const name = c.label || c.id;
    return {
      says: `On the machine it came from, its work was tracked at ${gateway}. ${name} here is for the same gateway.`,
      use: { id: c.id, button: `Use ${name}` },
    };
  }
  return {
    says: `On the machine it came from, its work was tracked at ${gateway}, and no connection here is for that gateway, so its boxes claim no work. Connect one under Settings → Work tracking.`,
    use: null,
  };
}
