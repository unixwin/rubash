x=ax
{
  read -r v
  (
    set -m
    (
      v=$(
        case "$x" in
          a*)
            printf '<%s>\n' "67:$x:$1:$#"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
