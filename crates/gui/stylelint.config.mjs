export default {
  plugins: [
    "./scripts/stylelint-no-color-literals.mjs",
    "./scripts/stylelint-no-font-size-literals.mjs",
  ],
  ignoreFiles: ["src/styles/tokens.css"],
  rules: {
    "vertebrae/no-color-literals": true,
    "vertebrae/no-font-size-literals": true,
    "declaration-property-value-disallowed-list": [
      { "text-transform": ["uppercase"] },
      { message: "uppercase label; write sentence case in the source" },
    ],
  },
};
