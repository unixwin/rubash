x=ax
{
  read -r v
  for i in 1 2 3; do
    for j in a b; do
      x+=a
      case "$x$i" in
        a*)
          (
            (
              x+=z
              printf '%s ' "9:$x:$1:$#"
              [[ $x = a* ]]
              exit "$?"
            ) &
            wait
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if (( i > 1 )); then continue 2; fi
    done
  done
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
