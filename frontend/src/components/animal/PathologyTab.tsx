import { useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { GuestHide } from '@/components/ui/guest-hide'
import { Can } from '@/components/auth'
import { PERMISSIONS } from '@/lib/permissions.generated'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import api from '@/lib/api'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { FileUpload, FileInfo } from '@/components/ui/file-upload'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { toast } from '@/components/ui/use-toast'
import { getApiErrorMessage } from '@/lib/apiError'
import { downloadFile } from '@/lib/download'
import { Upload, Download, FileText, Loader2 } from 'lucide-react'
import { TableEmptyRow } from '@/components/ui/empty-state'
import { useTableSort } from '@/hooks/useTableSort'
import { SortableTableHead } from '@/components/ui/sortable-table-head'
import { formatFileSize, uiLocale } from '@/lib/utils'

interface PathologyAttachment {
  id: string
  file_name: string
  file_size: number
  created_at: string
}

interface PathologyTabProps {
  animalId: string
  earTag: string
}

export function PathologyTab({ animalId, earTag }: PathologyTabProps) {
  const { t } = useTranslation()
  const queryClient = useQueryClient()

  const [showUploadDialog, setShowUploadDialog] = useState(false)
  const [files, setFiles] = useState<FileInfo[]>([])

  // 選檔後先留在瀏覽器，按「上傳」才送出；FileInfo 只有檔名與大小，檔案本體存在這裡
  const pendingFilesRef = useRef<Map<string, File>>(new Map())

  const { data: attachments } = useQuery({
    queryKey: ['animal-pathology', animalId],
    queryFn: async () => {
      const res = await api.get<PathologyAttachment[]>('/attachments', {
        params: { entity_type: 'pathology', entity_id: animalId },
      })
      return res.data
    },
    staleTime: 30_000,
  })

  const { sortedData: sortedAttachments, sort, toggleSort } = useTableSort(attachments)
  const rows = sortedAttachments ?? attachments ?? []

  const holdFile = async (file: File): Promise<FileInfo> => {
    const id = crypto.randomUUID()
    pendingFilesRef.current.set(id, file)
    return { id, file_name: file.name, file_path: '', file_size: file.size, file_type: file.type }
  }

  const closeUploadDialog = () => {
    setShowUploadDialog(false)
    setFiles([])
    pendingFilesRef.current.clear()
  }

  const uploadMutation = useMutation({
    // 一次送一個檔案：後端限制的是整個請求的大小
    mutationFn: async (uploadFiles: FileInfo[]) => {
      for (const info of uploadFiles) {
        const file = pendingFilesRef.current.get(info.id)
        if (!file) continue
        const body = new FormData()
        body.append('file', file)
        await api.post(`/animals/${animalId}/pathology/attachments`, body, {
          headers: { 'Content-Type': 'multipart/form-data' },
        })
        // 傳完就移除，中途失敗時重按「上傳」不會重複傳已成功的檔案
        pendingFilesRef.current.delete(info.id)
        setFiles((prev) => prev.filter((f) => f.id !== info.id))
      }
    },
    onSuccess: () => {
      toast({ title: t('common.success'), description: t('animalRecords.pathology.uploaded') })
      closeUploadDialog()
    },
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('animalRecords.pathology.uploadFailed')),
        variant: 'destructive',
      })
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ['animal-pathology', animalId] })
    },
  })

  const downloadMutation = useMutation({
    mutationFn: (file: PathologyAttachment) => downloadFile(`/attachments/${file.id}`, file.file_name),
    onError: (error: unknown) => {
      toast({
        title: t('common.error'),
        description: getApiErrorMessage(error, t('common.downloadFailed')),
        variant: 'destructive',
      })
    },
  })

  return (
    <>
      <Card className="overflow-hidden">
        <CardHeader className="flex flex-row items-center justify-between">
          <div>
            <CardTitle>{t('animalDetail.tabs.pathology')}</CardTitle>
            <CardDescription>{t('animalRecords.pathology.description')}</CardDescription>
          </div>
          <GuestHide>
            <Can permission={PERMISSIONS.ANIMAL_PATHOLOGY_UPLOAD}>
              <Button className="bg-status-purple-solid hover:bg-status-purple-solid/90" onClick={() => setShowUploadDialog(true)}>
                <Upload className="h-4 w-4 mr-2" />
                {t('animalRecords.pathology.uploadFile')}
              </Button>
            </Can>
          </GuestHide>
        </CardHeader>
        <CardContent>
          <div className="@container">

            {/* ── Table view: container ≥ 600px ── */}
            <div className="hidden @[600px]:block overflow-x-auto">
              <Table className="w-full" style={{ minWidth: 448 }}>
                <TableHeader>
                  <TableRow className="bg-muted/50 hover:bg-muted/50">
                    <SortableTableHead sortKey="file_name" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} style={{ minWidth: 150 }}>{t('animalRecords.pathology.fileName')}</SortableTableHead>
                    <SortableTableHead sortKey="file_size" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} style={{ width: 90 }}>{t('animalRecords.pathology.fileSize')}</SortableTableHead>
                    <SortableTableHead sortKey="created_at" currentSort={sort.column} currentDirection={sort.direction} onSort={toggleSort} style={{ width: 160 }}>{t('animalRecords.pathology.uploadedAt')}</SortableTableHead>
                    <TableHead style={{ width: 48 }} className="text-right">{t('common.actions')}</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.length === 0 ? (
                    <TableEmptyRow colSpan={4} icon={FileText} title={t('animalRecords.pathology.emptyTitle')} />
                  ) : (
                    rows.map((file) => (
                      <TableRow key={file.id}>
                        <TableCell style={{ minWidth: 150 }} className="font-medium whitespace-normal break-words">{file.file_name}</TableCell>
                        <TableCell style={{ width: 90 }}>{formatFileSize(file.file_size)}</TableCell>
                        <TableCell style={{ width: 160 }} className="text-xs text-muted-foreground">{new Date(file.created_at).toLocaleString(uiLocale(), { timeZone: 'Asia/Taipei' })}</TableCell>
                        <TableCell style={{ width: 48 }} className="text-right">
                          <Button variant="outline" size="icon" title={t('animalRecords.pathology.download')} onClick={() => downloadMutation.mutate(file)} disabled={downloadMutation.isPending}>
                            <Download className="h-4 w-4" />
                          </Button>
                        </TableCell>
                      </TableRow>
                    ))
                  )}
                </TableBody>
              </Table>
            </div>

            {/* ── Card view: container < 600px ── */}
            <div className="@[600px]:hidden space-y-3 py-1">
              {rows.length === 0 ? (
                <div className="flex flex-col items-center gap-2 py-10 text-muted-foreground">
                  <FileText className="h-8 w-8" />
                  <p className="text-sm">{t('animalRecords.pathology.emptyTitle')}</p>
                </div>
              ) : (
                rows.map((file) => (
                  <div key={file.id} className="rounded-lg border bg-card p-3 space-y-2">
                    <div className="flex items-start gap-2 text-sm font-medium text-foreground break-all">
                      <FileText className="h-4 w-4 shrink-0 mt-0.5 text-muted-foreground" />
                      <span>{file.file_name}</span>
                    </div>
                    <div className="text-xs text-muted-foreground">
                      {new Date(file.created_at).toLocaleString(uiLocale(), { timeZone: 'Asia/Taipei' })}
                      <span className="mx-1.5">·</span>
                      {formatFileSize(file.file_size)}
                    </div>
                    <div className="flex justify-end pt-1 border-t">
                      <Button variant="outline" size="icon" title={t('animalRecords.pathology.download')} onClick={() => downloadMutation.mutate(file)} disabled={downloadMutation.isPending}>
                        <Download className="h-4 w-4" />
                      </Button>
                    </div>
                  </div>
                ))
              )}
            </div>

          </div>
        </CardContent>
      </Card>

      <Dialog open={showUploadDialog} onOpenChange={(open) => { if (open) setShowUploadDialog(true); else if (!uploadMutation.isPending) closeUploadDialog() }}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t('animalRecords.pathology.uploadTitle')}</DialogTitle>
            <DialogDescription>{t('animalRecords.shared.earTagLine', { earTag })}</DialogDescription>
          </DialogHeader>
          <div className="py-4">
            <FileUpload
              value={files}
              onChange={setFiles}
              onUpload={holdFile}
              disabled={uploadMutation.isPending}
              accept=".pdf,.doc,.docx,.jpg,.jpeg,.png"
              placeholder={t('animalRecords.pathology.dropPlaceholder')}
              maxSize={25}
              maxFiles={20}
            />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={closeUploadDialog} disabled={uploadMutation.isPending}>
              {t('common.cancel')}
            </Button>
            <Button
              onClick={() => uploadMutation.mutate(files)}
              disabled={uploadMutation.isPending || files.length === 0}
              className="bg-status-success-solid hover:bg-status-success-solid/90"
            >
              {uploadMutation.isPending && <Loader2 className="h-4 w-4 mr-2 animate-spin" />}
              {t('animalRecords.pathology.upload')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}
