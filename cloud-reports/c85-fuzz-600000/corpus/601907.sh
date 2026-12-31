x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  case "$x$i" in
    a*)
      (
        set -m
        (
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          (( n+=1 ))
          printf '%s\n' "56:$x:$i:$j"
          false
          trap - ERR
          exit "$?"
        ) &
        wait %1
        echo "wait:$?"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if (( i > 1 )); then break; fi
  echo "iter:$?:$i"
done
echo "end:$?:$x"
