x=a
! false && {
  {
    read -r v
    v=$(
      printf '<%s>\n' "97:$x" >&2
      echo "err:$x" >&2
    )
    echo "sub:$?:$v"
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
