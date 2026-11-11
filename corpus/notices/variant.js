// The variant every program of the entry runs as, from `--variant <name>` (ADR 0006). An unknown one stops
// the program; each bug is a branch on its name in the one program it is in.
const VARIANTS = [
  "correct",
  "claim-types",
  "status-left-out",
  "ack-in-response",
  "stale-stops-fanout",
  "signature-unchecked",
  "alg-from-header",
  "issuer-prefix",
  "any-client",
];

const at = process.argv.indexOf("--variant");
const variant = at > 0 ? process.argv[at + 1] : process.env.NOTICES_VARIANT || "correct";
if (!VARIANTS.includes(variant)) {
  console.error(`unknown variant: ${variant}`);
  process.exit(2);
}

module.exports = { variant, VARIANTS };
