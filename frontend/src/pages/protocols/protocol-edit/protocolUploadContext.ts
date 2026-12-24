import { createContext } from 'react'

/** 目前編輯中的計畫 id；新計畫尚未存草稿時為 undefined */
export const ProtocolUploadContext = createContext<string | undefined>(undefined)
