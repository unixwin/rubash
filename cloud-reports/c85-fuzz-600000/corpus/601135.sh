x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  (
    (
      [[ -n $x ]] && {
        for i in 1 2 3; do
          if [[ $x = b* ]]; then break; fi
          {
            read -r v
            printf '%s\0' "81:$?:$x"
            :
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          :
        done
      } || echo "fallback:$?"
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
