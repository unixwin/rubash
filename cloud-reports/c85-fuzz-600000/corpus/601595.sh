x=ax
{
  case "$x" in
    a*|b*)
      (
        (
          x+=z
          printf '%s\0' "61:$?:$x" >&2
          [[ $x = a* ]]
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
