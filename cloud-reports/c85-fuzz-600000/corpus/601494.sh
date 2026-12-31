x=ax
{
  read -r v
  case "$x" in
    a|b?)
      (
        (
          {
            if ! false; then
              (( n+=1 ))
              printf '%s\n' "64:$x:$i:$j"
              (( n % 2 ))
            else
              echo "no:$x"
            fi
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          exit "$?"
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
