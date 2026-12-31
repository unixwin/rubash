x=ab
{
  read -r v
  i=0
  while (( i < 3 )); do
    (( ++i ))
    for j in a b; do
      if (( i > 1 )); then continue 2; fi
      case "$x$i" in
        a*)
          (
            set -m
            (
              if [[ -n $x ]]; then
                printf '%s\0' "21:$x:$i:$j"
                (( n % 2 ))
              else
                echo "no:$x"
              fi
            ) &
            wait %1
            echo "wait:$?"
          )
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      echo "iter:$?:$i"
    done
  done
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
