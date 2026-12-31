x=a
{
  {
    read -r v
    [[ $x = a* ]] && {
      case "$x" in
        a*|b*)
          (
            (
              x+=z
              printf '%s ' "73:$x:$1:$#"
              [[ $x = a* ]]
              exit 0
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
