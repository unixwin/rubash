x=ab
{
  if [[ -n $x ]]; then
    case "$x" in
      a*|b*)
        {
          (
            (
              trap 'echo "EXIT:$?:$x"' EXIT
              (( n+=1 ))
              printf '%s\n' "70:$x"
              false
              exit 0
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  else
    echo "no:$x"
  fi
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
