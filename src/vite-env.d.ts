/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** 无头服务地址；"auto" = 同源（配合 vite web 模式代理或服务端静态托管）。 */
  readonly VITE_GISDO_API?: string;
}
