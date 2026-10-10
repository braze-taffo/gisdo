import type { Config } from "tailwindcss";

export default {
  darkMode: ["class"],
  content: ["./index.html", "./src/**/*.{ts,tsx}"],
  theme: {
    extend: {
      colors: {
        app: "rgb(var(--bg) / <alpha-value>)",
        surface: "rgb(var(--surface) / <alpha-value>)",
        "surface-2": "rgb(var(--surface-2) / <alpha-value>)",
        "surface-3": "rgb(var(--surface-3) / <alpha-value>)",
        line: "rgb(var(--border) / <alpha-value>)",
        "line-strong": "rgb(var(--border-strong) / <alpha-value>)",
        fg: "rgb(var(--fg) / <alpha-value>)",
        "fg-2": "rgb(var(--fg-2) / <alpha-value>)",
        "fg-3": "rgb(var(--fg-3) / <alpha-value>)",
        accent: "rgb(var(--accent) / <alpha-value>)",
        "accent-hover": "rgb(var(--accent-hover) / <alpha-value>)",
        "accent-fg": "rgb(var(--accent-fg) / <alpha-value>)",
        "accent-subtle": "rgb(var(--accent-subtle) / <alpha-value>)",
        success: "rgb(var(--success) / <alpha-value>)",
        "success-subtle": "rgb(var(--success-subtle) / <alpha-value>)",
        warning: "rgb(var(--warning) / <alpha-value>)",
        "warning-subtle": "rgb(var(--warning-subtle) / <alpha-value>)",
        danger: "rgb(var(--danger) / <alpha-value>)",
        "danger-subtle": "rgb(var(--danger-subtle) / <alpha-value>)",
      },
      fontFamily: {
        sans: ['"Inter Variable"', '"Noto Sans SC Variable"', '"Segoe UI"', '"Microsoft YaHei UI"', "sans-serif"],
      },
      boxShadow: {
        sm: "0 1px 2px rgb(var(--shadow-rgb) / .05)",
        md: "0 4px 14px rgb(var(--shadow-rgb) / .08)",
        lg: "0 16px 44px rgb(var(--shadow-rgb) / .16)",
        focus: "0 0 0 3px rgb(var(--ring) / .18)",
      },
      animation: { "fade-up": "fade-up .35s ease-out both", pulseSoft: "pulse-soft 2.8s ease-in-out infinite" },
      keyframes: {
        "fade-up": { from: { opacity: "0", transform: "translateY(8px)" }, to: { opacity: "1", transform: "translateY(0)" } },
        "pulse-soft": { "0%,100%": { opacity: ".55" }, "50%": { opacity: "1" } }
      }
    }
  },
  plugins: []
} satisfies Config;
