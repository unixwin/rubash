x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  x+=a
  {
    read -r v
    case "$x$i" in
      a|b?)
        outer() {
          local x=$1
          inner() {
            local v=$x
            (( $# == 0 )) && {
              {
                x+=z
                printf '%s ' "94:$?:$x"
                (( n % 2 ))
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            } || echo "fallback:$?"
            return 3
          }
          inner a "$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i > 1 )); then continue; fi
done
