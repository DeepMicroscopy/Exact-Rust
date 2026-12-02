-- The products a personal access token is restricted to (a whitelist; a token without a row sees all products). Rust-only table; the
-- rows go with the token and with the product.
CREATE TABLE IF NOT EXISTS exact_rust_token_product (
    token_id   bigint NOT NULL REFERENCES users_personalaccesstoken (id) ON DELETE CASCADE,
    product_id bigint NOT NULL REFERENCES administration_product (id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, product_id)
);
