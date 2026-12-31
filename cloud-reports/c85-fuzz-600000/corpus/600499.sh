x=ax
trap 'echo "EXIT:$?:$x"' EXIT
(
  (
    case "$x" in
      a*|b*)
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          :
          {
            read -r v
            x+=z
            printf '<%s>\n' "11:$?:$x"
            echo "err:$x" >&2
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
          if (( i == 2 )); then continue; fi
        done
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
