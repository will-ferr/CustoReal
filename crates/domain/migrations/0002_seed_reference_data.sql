-- Minimal reference data for the system to work out-of-the-box.
-- Not user business data — base configuration reapplied on every fresh install.

INSERT INTO units_of_measure (code, description, allows_fraction) VALUES
    ('UN', 'Unidade', 0),
    ('KG', 'Quilograma', 1),
    ('G',  'Grama', 1),
    ('L',  'Litro', 1),
    ('ML', 'Mililitro', 1),
    ('CX', 'Caixa', 0),
    ('PCT','Pacote', 0);

INSERT INTO payment_methods (name, fee_percent) VALUES
    ('Dinheiro', '0'),
    ('Débito', '1.5'),
    ('Crédito à vista', '3.5'),
    ('Pix', '0');
