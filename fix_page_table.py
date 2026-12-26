with open('F:\\Auralis OS\\auralis-memory\\src\\page_table.rs', 'r') as f:
    lines = f.readlines()

# Remove lines 807-1738 (1-indexed) which is the test module
# That's indices 806 to 1737 (0-indexed)
new_lines = lines[:806]  # Keep up to line 806 (1-indexed)

with open('F:\\Auralis OS\\auralis-memory\\src\\page_table.rs', 'w') as f:
    f.writelines(new_lines)

print(f"Truncated file to {len(new_lines)} lines (was {len(lines)})")
