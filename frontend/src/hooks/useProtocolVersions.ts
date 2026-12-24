import { useQuery } from '@tanstack/react-query'

import api, { type ProtocolVersion } from '@/lib/api'

/** 計畫書的歷次版本（送審、補登、套用變更時各存一版）。 */
export function useProtocolVersions(protocolId?: string) {
  return useQuery({
    queryKey: ['protocol-versions', protocolId],
    queryFn: async () =>
      (await api.get<ProtocolVersion[]>(`/protocols/${protocolId}/versions`)).data,
    enabled: !!protocolId,
  })
}
