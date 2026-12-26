/**
 * 場區 3D 圖入口：開啟 3D 網站，並管理登入後才顯示的標記檔。
 * 3D 網站以本系統的登入讀取標記；登入過期時會請使用者開啟本頁更新登入。
 */

import { useRef } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Download, ExternalLink, Upload } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { PageHeader } from '@/components/ui/page-header'
import { toast } from '@/components/ui/use-toast'
import { FACILITY_MAP_LAYERS, facilityMapApi, type FacilityMapData } from '@/lib/api/facilityMap'
import { getApiErrorMessage } from '@/lib/apiError'
import { PERMISSIONS } from '@/lib/permissions.generated'
import { queryKeys } from '@/lib/queryKeys'
import { formatDateTime } from '@/lib/utils'
import { useAuthHasPermission } from '@/stores/auth'

const MAP_SITE_URL = 'https://3d.ipigsystem.asia/'

function downloadJson(data: FacilityMapData) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(data)], { type: 'application/json' }))
  const link = document.createElement('a')
  link.href = url
  link.download = 'facility-map.json'
  link.click()
  URL.revokeObjectURL(url)
}

export function FacilityMapPage() {
  const { t } = useTranslation()
  const queryClient = useQueryClient()
  const canManage = useAuthHasPermission()(PERMISSIONS.FACILITY_MAP_MANAGE)
  const fileInput = useRef<HTMLInputElement>(null)
  const { data: map, isLoading, isError } = useQuery({
    queryKey: queryKeys.facilityMap,
    queryFn: facilityMapApi.get,
  })

  const upload = useMutation({
    mutationFn: async (file: File) => {
      const text = await file.text()
      let data: FacilityMapData
      try {
        data = JSON.parse(text)
      } catch {
        throw new Error(t('facilityMap.notJson'))
      }
      return facilityMapApi.publish(data)
    },
    onSuccess: (updated) => {
      queryClient.setQueryData(queryKeys.facilityMap, updated)
      toast({ title: t('facilityMap.uploaded') })
    },
    onError: (err: unknown) =>
      toast({
        title: t('facilityMap.uploadFailed'),
        description: getApiErrorMessage(err),
        variant: 'destructive',
      }),
  })

  const markers = map?.updated_at ? map : null

  return (
    <div className="space-y-6">
      <PageHeader
        title={t('nav.erpFacilityMap')}
        description={t('facilityMap.description')}
        actions={
          <Button asChild>
            <a href={MAP_SITE_URL} target="_blank" rel="noreferrer">
              <ExternalLink className="mr-2 h-4 w-4" />
              {t('facilityMap.open')}
            </a>
          </Button>
        }
      />

      <Card>
        <CardHeader>
          <CardTitle className="text-base">{t('facilityMap.current')}</CardTitle>
        </CardHeader>
        <CardContent className="space-y-4">
          {isLoading && <p className="text-sm text-muted-foreground">{t('common.loading')}</p>}
          {isError && <p className="text-sm text-destructive">{t('facilityMap.loadFailed')}</p>}
          {map && !markers && <p className="text-sm text-muted-foreground">{t('facilityMap.never')}</p>}
          {markers && (
            <>
              <dl className="grid grid-cols-2 gap-4 sm:grid-cols-4">
                {FACILITY_MAP_LAYERS.map((layer) => (
                  <div key={layer}>
                    <dt className="text-sm text-muted-foreground">{t(`facilityMap.layer.${layer}`)}</dt>
                    <dd className="font-medium">
                      {t('facilityMap.count', { count: markers.data[layer].length })}
                    </dd>
                  </div>
                ))}
              </dl>
              <p className="text-sm text-muted-foreground">
                {t('facilityMap.updatedAt', { time: formatDateTime(markers.updated_at) })}
              </p>
            </>
          )}

          {canManage && (
            <div className="space-y-2 border-t pt-4">
              <div className="flex flex-wrap gap-2">
                <Button
                  variant="outline"
                  disabled={upload.isPending}
                  onClick={() => fileInput.current?.click()}
                >
                  <Upload className="mr-2 h-4 w-4" />
                  {t(upload.isPending ? 'facilityMap.uploading' : 'facilityMap.upload')}
                </Button>
                {markers && (
                  <Button variant="outline" onClick={() => downloadJson(markers.data)}>
                    <Download className="mr-2 h-4 w-4" />
                    {t('facilityMap.download')}
                  </Button>
                )}
              </div>
              <p className="text-sm text-muted-foreground">{t('facilityMap.uploadHint')}</p>
              <input
                ref={fileInput}
                type="file"
                accept=".json,application/json"
                className="hidden"
                aria-label={t('facilityMap.upload')}
                onChange={(e) => {
                  const file = e.target.files?.[0]
                  e.target.value = ''
                  if (file) upload.mutate(file)
                }}
              />
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
