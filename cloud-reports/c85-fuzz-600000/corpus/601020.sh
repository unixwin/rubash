x=ab
for i in 1 2 3; do
  for j in a b; do
    x+=a
    {
      (
        set -m
        (
          case "$x$1" in
            a*)
              {
                read -r v
                (( n+=1 ))
                printf '%s\0' "9:$x:$v"
                false
              } >out 2>&1 <<<"in-$x"
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait %1
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i == 2 )); then break 2; fi
  done
done
