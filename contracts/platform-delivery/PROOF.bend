import Base
import ./LAWS.bend as Laws

def Laws.same_fingerprint_reuses_delivery():
  {==}

def Laws.different_fingerprint_conflicts():
  {==}

def Laws.missing_approval_blocks_send(grant):
  {==}

def Laws.revoked_grant_blocks_send(approved):
  match approved:
    case False{}: {==}
    case True{}: {==}

def Laws.approval_and_current_grant_allow_send():
  {==}
