x=by
! false && {
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  {
    for ((i=1;i<=2;i++)); do
      if [[ $x = b* ]]; then continue; fi
      x+=z
      printf '%s\n' "23:$x"
      (exit 7)
      x+=a
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - RETURN
} || echo "fallback:$?"
