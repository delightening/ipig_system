import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { vi } from 'vitest'

import api from '@/lib/api'
import i18n from '@/lib/i18n'
import { ProtocolFileUpload } from '../ProtocolFileUpload'
import { ProtocolUploadContext } from '../protocolUploadContext'

const pdf = () => new File(['%PDF-1.4'], 'a.pdf', { type: 'application/pdf' })
const input = () => screen.getByLabelText('附件')

afterEach(() => vi.restoreAllMocks())

describe('ProtocolFileUpload', () => {
  it('選檔後上傳到計畫附件，表單存的是伺服器回傳的檔案參照', async () => {
    const post = vi.spyOn(api, 'post').mockResolvedValue({
      data: [{ id: 'f1', file_name: 'a.pdf', file_path: 'protocols/f1.pdf', file_size: 8, mime_type: 'application/pdf' }],
    })
    const onChange = vi.fn()
    render(
      <ProtocolUploadContext.Provider value="p1">
        <ProtocolFileUpload placeholder="附件" onChange={onChange} />
      </ProtocolUploadContext.Provider>,
    )

    fireEvent.change(input(), { target: { files: [pdf()] } })

    await waitFor(() => expect(onChange).toHaveBeenCalledTimes(1))
    expect(post).toHaveBeenCalledWith('/protocols/p1/attachments', expect.any(FormData), expect.anything())
    expect(onChange.mock.calls[0][0]).toEqual([
      expect.objectContaining({ id: 'f1', file_path: 'protocols/f1.pdf' }),
    ])
  })

  it('尚未存草稿時停用，並提示先儲存', () => {
    render(<ProtocolFileUpload placeholder="附件" />)
    expect(input()).toBeDisabled()
    expect(screen.getByText(i18n.t('aup.attachments.saveDraftFirst'))).toBeInTheDocument()
  })

  it('舊草稿只有檔名的附件會提示重新選擇', () => {
    render(
      <ProtocolUploadContext.Provider value="p1">
        <ProtocolFileUpload
          placeholder="附件"
          value={[{ id: 'local-1', file_name: 'old.pdf', file_path: '', file_size: 1 }]}
        />
      </ProtocolUploadContext.Provider>,
    )
    expect(screen.getByText(i18n.t('aup.attachments.missingFile'))).toBeInTheDocument()
  })
})
