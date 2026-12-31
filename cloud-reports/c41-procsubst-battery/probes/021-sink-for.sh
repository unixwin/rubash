printf 'h\ni\n' > >(for k in 5 6; do read -r v; echo "$k$v"; done)
