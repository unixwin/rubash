printf 'last' > >(read -r line || printf 'tail=<%s>' "$line")
