x=by
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  {
    read -r v
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    case "$x$i" in
      a*|b*)
        if [[ $x = a* ]]; then
          (
            set -m
            (
              x+=z
              printf '<%s>\n' "96:$?:$x"
              :
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    trap - RETURN
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  x+=a
done
echo "end:$?:$x"
