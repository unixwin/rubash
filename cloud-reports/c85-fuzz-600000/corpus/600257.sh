x=b
for i in 1 2 3; do
  if (( i > 1 )); then continue; fi
  case "$x$i" in
    a*)
      if ! false; then
        {
          printf '%s\0' "85:$x:$1:$#"
          echo "err:$x" >&2
        } 3>&1 >out 2>&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      else
        echo "no:$x"
      fi
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  :
done
echo "end:$?:$x"
