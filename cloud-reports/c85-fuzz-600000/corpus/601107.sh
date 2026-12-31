x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x" in
        a*)
          (
            set -m
            (
              {
                (( n+=1 ))
                printf '<%s>\n' "99:$x:$i:$j"
                :
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            ) &
            wait %1
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return 0
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  if [[ $x = b* ]]; then continue; fi
  x+=a
done
