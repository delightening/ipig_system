import type { TFunction } from 'i18next'

/** 距離期限還有多久；已過期回「已到期」。 */
export function formatCountdown(deadline: string, t: TFunction, now: Date = new Date()): string {
  const diff = new Date(deadline).getTime() - now.getTime()
  if (!Number.isFinite(diff) || diff <= 0) {
    return t('animalActions.euthanasia.countdown.expired')
  }
  const hours = Math.floor(diff / (1000 * 60 * 60))
  const minutes = Math.floor((diff % (1000 * 60 * 60)) / (1000 * 60))
  if (hours > 0) {
    return t('animalActions.euthanasia.countdown.hoursMinutes', { hours, minutes })
  }
  return t('animalActions.euthanasia.countdown.minutes', { minutes })
}
