x=a
case "$x" in
  a*)
    if [[ -n $x ]]; then
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          {
            v=$(
              printf '%s\0' "5:$x:$v" >&2
              (( n % 2 ))
            )
            echo "sub:$?:$v"
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i == 2 )); then continue 2; fi
          echo "iter:$?:$i"
        done
      done
    else
      echo "no:$x"
    fi
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
