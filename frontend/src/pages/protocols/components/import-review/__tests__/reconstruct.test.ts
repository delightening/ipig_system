import { describe, expect, it } from 'vitest'

import type { ReviewCommentResponse, VetReviewAssignment } from '@/types/aup'

import { reconstructReviews } from '../reconstruct'

const base = { reviewer_id: null, reviewer_name: '院外委員', review_stage: 'UNDER_REVIEW' }

describe('reconstructReviews', () => {
  it('帶回意見、回覆與獸醫簽署的原始時間，重存時不會變成當下', () => {
    const comments = [
      { ...base, id: 'c1', content: '請補充', created_at: '2026-07-28T02:15:00Z' },
      { ...base, id: 'r1', parent_comment_id: 'c1', content: '已補充', created_at: '2026-07-28T07:40:00Z' },
    ] as unknown as ReviewCommentResponse[]
    const vet: VetReviewAssignment = {
      vet_id: 'v1',
      review_form: { items: [], signed_at: '2026-07-25T00:00:00Z' },
    }

    const result = reconstructReviews(comments, vet)

    expect(result.committeeReviewers[0].first_round[0]).toMatchObject({
      reply: '已補充',
      commented_at: '2026-07-28T02:15:00Z',
      replied_at: '2026-07-28T07:40:00Z',
    })
    expect(result.vetReview.signed_at).toBe('2026-07-25T00:00:00Z')
  })
})
