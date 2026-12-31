x=ax
trap 'echo "EXIT:$?:$x"' EXIT
{
  read -r v
  for i in 1 2 3; do
    if (( i > 1 )); then break; fi
    case "$x" in
      [ab]*)
        (
          set -m
          (
            (( n+=1 ))
            printf '<%s>\n' "95:$x:$1:$#" >&2
            false
            exit "$?"
          ) &
          wait -f %+
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    x+=a
  done
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
