import i18n from '@/lib/i18n'
import { defaultFormData } from '../constants'
import { mergeProtocolData } from '../mergeProtocolData'

describe('mergeProtocolData', () => {
  it('修改合併結果不會改到共用的預設值', () => {
    const merged = mergeProtocolData({ title: 'A' }, defaultFormData, i18n.t)
    merged.working_content.animals.animals[0].species = 'pig'
    merged.working_content.animals.animals[0].number = 6

    expect(defaultFormData.working_content.animals.animals[0]).toMatchObject({ species: '', number: 0 })
  })
})
