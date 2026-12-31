x=b
if (( $# == 0 )); then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        read -r v
        for i in 1 2 3; do
          for j in a b; do
            echo "iter:$?:$i"
            printf '%s ' "86:$x:$1:$#"
            (exit 6)
            if (( i == 2 )); then break 2; fi
          done
        done
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 3
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer ab "$x"
else
  echo "no:$x"
fi
