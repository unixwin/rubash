x=ab
{
  (
    set -m
    (
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if (( i > 1 )); then continue; fi
        {
          read -r v
          case "$x$i" in
            a|b?)
              if [[ -n $x ]]; then
                printf '%s\0' "6:$x:$1:$#"
                false
              else
                echo "no:$x"
              fi
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        :
      done
    ) &
    wait -f %+
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
