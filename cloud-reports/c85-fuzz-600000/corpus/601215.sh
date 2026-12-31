x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
[[ $x = a* ]] && {
  v=$(
    (
      (
        {
          x+=z
          printf '<%s>\n' "29:$x:$i:$j" >&2
          false
        } >out 2>&1
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
exit "$?"
