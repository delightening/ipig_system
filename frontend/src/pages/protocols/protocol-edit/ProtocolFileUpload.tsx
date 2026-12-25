import { useContext } from 'react'
import { useTranslation } from 'react-i18next'

import { FileUpload, type FileInfo, type FileUploadProps } from '@/components/ui/file-upload'
import api from '@/lib/api'
import { ProtocolUploadContext } from './protocolUploadContext'

interface UploadedFile {
  id: string
  file_name: string
  file_path: string
  file_size: number
  mime_type: string
}

async function uploadProtocolFile(protocolId: string, file: File): Promise<FileInfo> {
  const body = new FormData()
  body.append('file', file)
  const { data } = await api.post<UploadedFile[]>(`/protocols/${protocolId}/attachments`, body, {
    headers: { 'Content-Type': 'multipart/form-data' },
  })
  const [uploaded] = data
  if (!uploaded) throw new Error('Upload returned no file')
  return {
    id: uploaded.id,
    file_name: uploaded.file_name,
    file_path: uploaded.file_path,
    file_size: uploaded.file_size,
    file_type: uploaded.mime_type,
  }
}

/**
 * 計畫書表單用的檔案上傳：選檔後立即上傳到計畫附件，表單只存檔案參照。
 * 附件掛在計畫 id 底下，所以新計畫要先存草稿才能上傳。
 */
export function ProtocolFileUpload(props: Omit<FileUploadProps, 'onUpload'>) {
  const { t } = useTranslation()
  const protocolId = useContext(ProtocolUploadContext)
  // 舊版表單只記檔名、沒有上傳檔案
  const hasMissingFile = props.value?.some((f) => !f.file_path) ?? false

  return (
    <div className="space-y-2">
      <FileUpload
        {...props}
        disabled={props.disabled || !protocolId}
        hint={protocolId ? props.hint : t('aup.attachments.saveDraftFirst')}
        onUpload={protocolId ? (file) => uploadProtocolFile(protocolId, file) : undefined}
      />
      {hasMissingFile && (
        <p className="text-sm text-status-warning-text">{t('aup.attachments.missingFile')}</p>
      )}
    </div>
  )
}
